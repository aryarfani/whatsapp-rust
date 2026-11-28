use std::{
    env, fs,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};

use anyhow::{Context, Result};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: SocketAddrV4,
    pub data_dir: PathBuf,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let port = match env::var("CALL_RECORDER_PORT") {
            Ok(value) => value.parse::<u16>().context("invalid CALL_RECORDER_PORT")?,
            Err(env::VarError::NotPresent) => 3030,
            Err(error) => return Err(error.into()),
        };
        let data_dir = env::var_os("CALL_RECORDER_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("data"));
        Ok(Self {
            bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
            data_dir: std::path::absolute(data_dir)?,
        })
    }

    pub fn prepare(&self) -> Result<()> {
        fs::create_dir_all(self.data_dir.join("sessions"))?;
        fs::create_dir_all(self.recordings())?;
        Ok(())
    }

    pub fn lock_data(&self) -> Result<fs::File> {
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.data_dir.join("app.lock"))?;
        lock.try_lock()
            .context("Another Call Recorder process is using this data directory")?;
        Ok(lock)
    }

    pub fn frontend(&self) -> Result<Option<PathBuf>> {
        let frontend = PathBuf::from("web/dist");
        if !frontend.join("index.html").is_file() {
            return Ok(None);
        }
        let frontend = frontend.canonicalize()?;
        let data_dir = self.data_dir.canonicalize()?;
        anyhow::ensure!(
            !data_dir.starts_with(&frontend),
            "The data directory must be outside web/dist"
        );
        Ok(Some(frontend))
    }

    pub fn session(&self, account: Uuid) -> PathBuf {
        self.data_dir
            .join("sessions")
            .join(format!("{account}.sqlite"))
    }

    pub fn recordings(&self) -> PathBuf {
        self.data_dir.join("recordings")
    }
}
