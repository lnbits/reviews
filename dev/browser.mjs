import assert from 'node:assert/strict'
import { createRequire } from 'node:module'

const { chromium } = createRequire(
  process.env.LNBITS_CORE_PATH + '/package.json',
)('playwright')
const config = createRequire(import.meta.url)('../config.json')
const { BASE_URL: base, ADMIN_TOKEN: token, ENTRY_ID: id } = process.env
assert.equal(new URL(base).hostname, '127.0.0.1')
const browser = await chromium.launch()
const errors = []

async function visit(path, width, owner, exercise) {
  const context = await browser.newContext({
    viewport: { width, height: width === 390 ? 844 : 960 },
  })
  try {
    if (owner)
      await context.addCookies([
        { name: 'cookie_access_token', value: token, url: base },
        { name: 'is_lnbits_user_authorized', value: 'true', url: base },
      ])
    await context.route('**/*', (route) =>
      new URL(route.request().url()).origin === base
        ? route.continue()
        : route.abort(),
    )
    const page = await context.newPage()
    page.setDefaultTimeout(20000)
    await page.addInitScript(() => {
      if (window === window.top)
        localStorage.setItem('lnbits.disclaimerShown', 'true')
    })
    page.on('pageerror', (err) => errors.push(err.message))
    page.on('console', (msg) => {
      if (/content security policy|violates.*directive/i.test(msg.text()))
        errors.push(msg.text())
    })
    await page.goto(base + path + '?dark=' + (width === 390))
    const frame = page.frameLocator('iframe.wasm-extension-frame')
    await exercise(frame, width, page)
    await frame
      .locator('body')
      .evaluate(() => document.fonts.ready.then(() => true))
    assert.ok(
      await frame
        .locator('html')
        .evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      'Horizontal overflow at ' + width,
    )
    assert.equal(await frame.getByRole('alert').count(), 0)
    if (process.env.SCREENSHOTS)
      await page.screenshot({
        path: 'dist/' + (owner ? 'owner' : 'public') + '-' + width + '.png',
      })
  } finally {
    await context.close()
  }
}

async function management(frame) {
  await frame.getByText('Fixture', { exact: true }).first().waitFor()
  await frame
    .getByRole('button', { name: 'Pause', exact: true })
    .first()
    .click()
  await frame
    .getByRole('button', { name: 'Resume', exact: true })
    .first()
    .click()
  await frame
    .getByRole('button', { name: 'Pause', exact: true })
    .first()
    .waitFor()
  await frame.getByText('Edit listing', { exact: true }).first().click()
  await frame
    .locator('details[open] [name=description]')
    .first()
    .fill('Edited in Chromium')
  await frame.getByRole('button', { name: 'Save', exact: true }).first().click()
  await frame
    .locator('p')
    .filter({ hasText: 'Edited in Chromium' })
    .first()
    .waitFor()
}

async function customer(frame, width, page) {
  await frame.getByText('Fixture', { exact: true }).first().waitFor()
  const review = 'Browser ' + width
  await frame.locator('input[name=name]').fill('Reviewer')
  await frame.locator('textarea[name=comment]').fill(review)
  await frame.locator('input[name=rating]').fill('750')
  await frame.getByRole('button', { name: 'Publish review' }).click()
  await frame.getByText('Review published', { exact: true }).waitFor()
  await frame.locator('input[name=search]').fill(review)
  const requested = page.waitForRequest((req) =>
    req.url().includes('/api/v1/ext/reviews/view/'),
  )
  await frame.getByRole('button', { name: 'Filter', exact: true }).click()
  assert.equal(
    new URL((await requested).url()).searchParams.get('search'),
    review,
  )
  await frame.getByText(review, { exact: true }).waitFor()
  await frame
    .getByText('Example', { exact: true })
    .first()
    .waitFor({ state: 'hidden' })
}

try {
  for (const width of [1440, 390]) {
    const prefix = '/ext/' + config.id
    await visit(prefix, width, true, management)
    if (config.ui_routes.some((route) => route.path.includes('/p/')))
      await visit(prefix + '/p/' + id, width, false, customer)
  }
  assert.deepEqual(errors, [])
  console.log('Verified desktop and mobile LNbits frames', config.id)
} finally {
  await browser.close()
}
