use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, ensure};
use diesel::{
    Connection, OptionalExtension, QueryDsl, RunQueryDsl, connection::SimpleConnection,
    expression_methods::ExpressionMethods, prelude::*,
};
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::{
    diagnostics::Diagnostics,
    domain::{Account, Call},
};

diesel::table! {
    accounts (id) {
        id -> Text,
        phone -> Text,
        document -> Text,
    }
}

diesel::table! {
    calls (id) {
        id -> Text,
        account_id -> Text,
        upstream_id -> Text,
        started_at -> BigInt,
        active -> Bool,
        document -> Text,
    }
}

diesel::table! {
    call_diagnostics (call_id) {
        call_id -> Text,
        document -> Text,
    }
}

diesel::table! {
    dashboard_settings (id) {
        id -> Integer,
        openrouter_key -> Nullable<Text>,
        transcription_model -> Nullable<Text>,
        password_hash -> Nullable<Text>,
    }
}

diesel::table! {
    call_transcripts (call_id) {
        call_id -> Text,
        text -> Text,
    }
}

const DASHBOARD_SETTINGS_ID: i32 = 1;

pub struct Database(SqliteConnection);

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        let path = path
            .to_str()
            .context("metadata path must be valid Unicode")?;
        let mut connection = SqliteConnection::establish(path)?;
        connection.batch_execute(
            "PRAGMA busy_timeout = 5000; PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;",
        )?;
        connection.immediate_transaction::<_, anyhow::Error, _>(|connection| {
            #[derive(QueryableByName)]
            struct Version {
                #[diesel(sql_type = diesel::sql_types::Integer)]
                user_version: i32,
            }
            let version = diesel::sql_query("PRAGMA user_version")
                .get_result::<Version>(connection)?
                .user_version;
            ensure!(
                (0..=4).contains(&version),
                "unsupported metadata schema version {version}"
            );
            if version == 0 {
                connection.batch_execute(include_str!("../migrations/001_initial.sql"))?;
            }
            if version < 2 {
                connection.batch_execute(concat!(
                    include_str!("../migrations/002_call_diagnostics.sql"),
                    "\nPRAGMA user_version = 2;"
                ))?;
            }
            if version < 3 {
                connection.batch_execute(concat!(
                    include_str!("../migrations/003_dashboard_settings.sql"),
                    "\nPRAGMA user_version = 3;"
                ))?;
            }
            if version < 4 {
                connection.batch_execute(concat!(
                    include_str!("../migrations/004_call_transcripts.sql"),
                    "\nPRAGMA user_version = 4;"
                ))?;
            }
            Ok(())
        })?;
        Ok(Self(connection))
    }

    pub(crate) fn transcription_settings(&mut self) -> Result<(Option<String>, Option<String>)> {
        use dashboard_settings as settings;
        Ok(settings::table
            .find(DASHBOARD_SETTINGS_ID)
            .select((settings::openrouter_key, settings::transcription_model))
            .first(&mut self.0)?)
    }

    pub(crate) fn save_transcription_settings(
        &mut self,
        key: Option<&str>,
        model: &str,
    ) -> Result<()> {
        use dashboard_settings as settings;
        diesel::update(settings::table.find(DASHBOARD_SETTINGS_ID))
            .set((
                settings::transcription_model.eq(model),
                key.map(|key| settings::openrouter_key.eq(key)),
            ))
            .execute(&mut self.0)?;
        Ok(())
    }

    pub(crate) fn dashboard_password_hash(&mut self) -> Result<Option<String>> {
        use dashboard_settings as settings;
        Ok(settings::table
            .find(DASHBOARD_SETTINGS_ID)
            .select(settings::password_hash)
            .first(&mut self.0)?)
    }

    pub(crate) fn save_dashboard_password_hash(&mut self, hash: &str) -> Result<()> {
        use dashboard_settings as settings;
        diesel::update(settings::table.find(DASHBOARD_SETTINGS_ID))
            .set(settings::password_hash.eq(hash))
            .execute(&mut self.0)?;
        Ok(())
    }

    pub fn diagnostics(&mut self, id: Uuid) -> Result<Option<Diagnostics>> {
        decode_optional(
            call_diagnostics::table
                .find(id.to_string())
                .select(call_diagnostics::document)
                .first::<String>(&mut self.0)
                .optional()?,
        )
    }

    pub fn call_transcript(&mut self, id: Uuid) -> Result<Option<String>> {
        Ok(call_transcripts::table
            .find(id.to_string())
            .select(call_transcripts::text)
            .first(&mut self.0)
            .optional()?)
    }

    pub fn save_call_transcript(&mut self, id: Uuid, text: &str) -> Result<()> {
        diesel::insert_into(call_transcripts::table)
            .values((
                call_transcripts::call_id.eq(id.to_string()),
                call_transcripts::text.eq(text),
            ))
            .on_conflict(call_transcripts::call_id)
            .do_update()
            .set(call_transcripts::text.eq(text))
            .execute(&mut self.0)?;
        Ok(())
    }

    pub fn save_diagnostics(&mut self, id: Uuid, diagnostics: &Diagnostics) -> Result<()> {
        let document = serde_json::to_string(diagnostics)?;
        diesel::insert_into(call_diagnostics::table)
            .values((
                call_diagnostics::call_id.eq(id.to_string()),
                call_diagnostics::document.eq(&document),
            ))
            .on_conflict(call_diagnostics::call_id)
            .do_update()
            .set(call_diagnostics::document.eq(&document))
            .execute(&mut self.0)?;
        Ok(())
    }

    pub fn insert_account(&mut self, account: &Account) -> Result<()> {
        diesel::insert_into(accounts::table)
            .values((
                accounts::id.eq(account.id.to_string()),
                accounts::phone.eq(&account.phone),
                accounts::document.eq(serde_json::to_string(account)?),
            ))
            .execute(&mut self.0)?;
        Ok(())
    }

    pub fn save_account(&mut self, account: &Account) -> Result<()> {
        let rows = diesel::update(accounts::table.find(account.id.to_string()))
            .set(accounts::document.eq(serde_json::to_string(account)?))
            .execute(&mut self.0)?;
        ensure!(rows == 1, "account does not exist");
        Ok(())
    }

    pub fn account(&mut self, id: Uuid) -> Result<Option<Account>> {
        decode_optional(
            accounts::table
                .find(id.to_string())
                .select(accounts::document)
                .first::<String>(&mut self.0)
                .optional()?,
        )
    }

    pub fn accounts(&mut self) -> Result<Vec<Account>> {
        decode_all(
            accounts::table
                .select(accounts::document)
                .order_by(accounts::id)
                .load::<String>(&mut self.0)?,
        )
    }

    pub fn insert_call(&mut self, call: &Call) -> Result<bool> {
        let rows = diesel::insert_into(calls::table)
            .values((
                calls::id.eq(call.id.to_string()),
                calls::account_id.eq(call.account_id.to_string()),
                calls::upstream_id.eq(&call.upstream_id),
                calls::started_at.eq(call.started_at.timestamp_micros()),
                calls::active.eq(call.status.is_active()),
                calls::document.eq(serde_json::to_string(call)?),
            ))
            .on_conflict((calls::account_id, calls::upstream_id))
            .do_nothing()
            .execute(&mut self.0)?;
        Ok(rows == 1)
    }

    pub fn save_call(&mut self, call: &Call) -> Result<()> {
        let rows = diesel::update(calls::table.find(call.id.to_string()))
            .set((
                calls::active.eq(call.status.is_active()),
                calls::document.eq(serde_json::to_string(call)?),
            ))
            .execute(&mut self.0)?;
        ensure!(rows == 1, "call does not exist");
        Ok(())
    }

    pub fn call(&mut self, id: Uuid) -> Result<Option<Call>> {
        decode_call_optional(
            calls::table
                .find(id.to_string())
                .select((calls::document, calls::upstream_id))
                .first::<(String, String)>(&mut self.0)
                .optional()?,
        )
    }

    pub fn calls(
        &mut self,
        active: bool,
        account_id: Option<Uuid>,
        before: Option<(i64, Uuid)>,
        limit: i64,
    ) -> Result<Vec<Call>> {
        let mut query = calls::table
            .filter(calls::active.eq(active))
            .select((calls::document, calls::upstream_id))
            .into_boxed();
        if let Some(account_id) = account_id {
            query = query.filter(calls::account_id.eq(account_id.to_string()));
        }
        if let Some((time, id)) = before {
            query = query.filter(
                calls::started_at
                    .lt(time)
                    .or(calls::started_at.eq(time).and(calls::id.lt(id.to_string()))),
            );
        }
        decode_calls(
            query
                .order((calls::started_at.desc(), calls::id.desc()))
                .limit(limit)
                .load::<(String, String)>(&mut self.0)?,
        )
    }
}

fn decode_call_optional(row: Option<(String, String)>) -> Result<Option<Call>> {
    row.map(decode_call).transpose()
}

fn decode_calls(rows: Vec<(String, String)>) -> Result<Vec<Call>> {
    rows.into_iter().map(decode_call).collect()
}

fn decode_call((json, upstream_id): (String, String)) -> Result<Call> {
    let mut call: Call = serde_json::from_str(&json)?;
    call.upstream_id = upstream_id;
    Ok(call)
}

fn decode_optional<T: DeserializeOwned>(document: Option<String>) -> Result<Option<T>> {
    document
        .map(|json| serde_json::from_str(&json).map_err(Into::into))
        .transpose()
}

fn decode_all<T: DeserializeOwned>(documents: Vec<String>) -> Result<Vec<T>> {
    documents
        .into_iter()
        .map(|json| serde_json::from_str(&json).map_err(Into::into))
        .collect()
}

#[derive(Clone)]
pub struct Store(Arc<Mutex<Database>>);

impl Store {
    pub fn new(database: Database) -> Self {
        Self(Arc::new(Mutex::new(database)))
    }

    pub async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Database) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let database = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut database = database
                .lock()
                .map_err(|_| anyhow::anyhow!("metadata lock poisoned"))?;
            operation(&mut database)
        })
        .await?
    }
}
