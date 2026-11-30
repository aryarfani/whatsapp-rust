import { expect, test } from '@playwright/test'

test('saves a model without replacing its key and keeps settings usable on mobile', async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  let settings = { keyConfigured: true, model: 'openai/whisper-large-v3-turbo' }
  await page.addInitScript(() => {
    class FixtureEventSource extends EventTarget {
      onopen: (() => void) | null = null
      constructor() { super(); queueMicrotask(() => this.onopen?.()) }
      close() {}
    }
    Object.defineProperty(window, 'EventSource', { value: FixtureEventSource })
  })
  await page.route('**/api/**', route => {
    const request = route.request()
    const path = new URL(request.url()).pathname
    if (path === '/api/settings/transcription') {
      if (request.method() === 'PUT') {
        expect(request.postDataJSON()).toEqual({ model: 'openai/whisper-1' })
        settings = { ...settings, model: 'openai/whisper-1' }
      }
      return route.fulfill({ json: settings })
    }
    if (path === '/api/settings/password') {
      expect(request.method()).toBe('PUT')
      expect(request.postDataJSON()).toEqual({ currentPassword: 'fixture-old', newPassword: 'fixture-new', confirmPassword: 'fixture-new' })
      return route.fulfill({ status: 204 })
    }
    return route.fulfill({ json: [] })
  })
  await page.goto('/')
  await page.getByRole('link', { name: 'Settings' }).click()
  await expect(page).toHaveURL(/\/settings$/)
  await expect(page.getByRole('link', { name: 'Settings' })).toHaveAttribute('aria-current', 'page')
  const model = page.getByLabel('Transcription model')
  await expect(model).toHaveValue('openai/whisper-large-v3-turbo')
  await expect(page.getByLabel('OpenRouter API key')).toHaveValue('')
  await expect(page.getByText('Key configured')).toBeVisible()
  await page.screenshot({ path: info.outputPath('call-recorder-settings.png') })
  await model.fill('openai/whisper-1')
  await page.getByRole('button', { name: 'Save transcription settings' }).click()
  await expect(page.getByText('Transcription settings saved.')).toBeVisible()
  await page.reload()
  await expect(model).toHaveValue('openai/whisper-1')
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(page.getByLabel('Confirm new password')).toBeVisible()
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390)
  await page.screenshot({ path: info.outputPath('call-recorder-settings-mobile.png'), fullPage: true })
  await page.getByLabel('Current password').fill('fixture-old')
  await page.getByLabel('New password', { exact: true }).fill('fixture-new')
  await page.getByLabel('Confirm new password').fill('wrong')
  const changePassword = page.getByRole('button', { name: 'Change password' })
  await changePassword.click()
  await expect(page.getByText('The new passwords do not match.')).toBeVisible()
  await page.getByLabel('Confirm new password').fill('fixture-new')
  await Promise.all([page.waitForEvent('domcontentloaded'), changePassword.click()])
  await expect(page.getByLabel('Current password')).toHaveValue('')
})
