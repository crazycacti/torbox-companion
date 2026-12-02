const { test, expect } = require('@playwright/test');

const origin = process.env.TORBOX_TEST_URL || 'http://127.0.0.1:3000';
const fixtureKey = 'scroll-regression-fixture';
const timestamp = '2025-01-01T00:00:00Z';
const user = {
    id: 1, auth_id: 'fixture', created_at: timestamp, updated_at: timestamp, plan: 1,
    total_downloaded: 0, customer: '', is_subscribed: true, premium_expires_at: timestamp,
    cooldown_until: timestamp, email: 'fixture@example.test', user_referral: '', base_email: '',
    total_bytes_downloaded: 0, total_bytes_uploaded: 0, torrents_downloaded: 0,
    web_downloads_downloaded: 0, usenet_downloads_downloaded: 0, additional_concurrent_slots: 0,
    long_term_seeding: false, long_term_storage: false, is_vendor: false, purchases_referred: 0,
};

if (process.env.PLAYWRIGHT_CHROMIUM_CHANNEL) {
    test.use({ channel: process.env.PLAYWRIGHT_CHROMIUM_CHANNEL });
}

async function openTab(page, name, mobile = false) {
    if (mobile) {
        await page.getByRole('button', { name: 'Toggle menu' }).click();
    }
    await page.getByRole(mobile ? 'button' : 'tab', { name, exact: true }).click();
}

async function swipe(page, body) {
    const mouse = await page.context().newCDPSession(page);
    const rect = await body.boundingBox();
    const x = Math.round(rect.x + rect.width * 0.7);
    const start = Math.round(rect.y + rect.height * 0.85);
    const end = Math.round(rect.y + rect.height * 0.12);
    try {
        for (let swipe = 0; swipe < 4; swipe++) {
            await mouse.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y: start }] });
            for (let step = 1; step <= 12; step++) {
                const y = Math.round(start + (end - start) * step / 12);
                await mouse.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x, y }] });
                await page.waitForTimeout(13);
            }
            await mouse.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
            await page.waitForTimeout(180);
        }
    } finally {
        await mouse.detach();
    }
}

test.beforeEach(async ({ page }) => {
    await page.route(origin + '/api/**', async route => {
        const path = new URL(route.request().url()).pathname;
        const data = path.endsWith('/user/me') ? user : [];
        await route.fulfill({ json: { success: true, detail: 'Fixture response', data } });
    });
    await page.addInitScript(key => localStorage.setItem('api_key', key), fixtureKey);
    await page.goto(origin + '/dashboard', { waitUntil: 'networkidle' });
});

for (const mobile of [false, true]) {
    test.describe(mobile ? 'Touch' : 'Desktop', () => {
        test.use({ viewport: { width: mobile ? 390 : 1514, height: 720 }, isMobile: mobile, hasTouch: mobile });

        test('keeps keyboard focus visible without the browser tap overlay', async ({ page }) => {
            const toggle = page.getByRole('button', { name: 'Toggle menu' });
            if (mobile) {
                await expect(toggle).toHaveAttribute('aria-expanded', 'false');
                await toggle.tap();
                await expect(toggle).toHaveAttribute('aria-expanded', 'true');
            }
            const role = mobile ? 'button' : 'tab';
            const overview = page.getByRole(role, { name: 'Overview', exact: true });
            const automations = page.getByRole(role, { name: 'Automations', exact: true });
            if (!mobile) {
                await expect(overview).toHaveAttribute('aria-selected', 'true');
                await expect(automations).toHaveAttribute('aria-selected', 'false');
            }
            if (await page.evaluate(() => CSS.supports('-webkit-tap-highlight-color', 'transparent'))) {
                await expect(automations).toHaveCSS('-webkit-tap-highlight-color', 'rgba(0, 0, 0, 0)');
            }
            await overview.focus();
            await page.keyboard.press('Tab');
            await expect(automations).toBeFocused();
            await expect(automations).not.toHaveCSS('box-shadow', 'none');
            if (mobile) await automations.tap();
            else await automations.click();
            await expect(page.getByRole('button', { name: 'Create Rule' })).toBeVisible();
            if (mobile) await expect(toggle).toHaveAttribute('aria-expanded', 'false');
            else {
                await expect(overview).toHaveAttribute('aria-selected', 'false');
                await expect(automations).toHaveAttribute('aria-selected', 'true');
            }
        });

        test('scrolls the rule preset to Conditions with Save stationary', async ({ page }) => {
            await openTab(page, 'Automations', mobile);
            await page.getByRole('button', { name: /Delete Inactive/ }).click();
            const dialog = page.getByRole('dialog', { name: 'Create Automation Rule' });
            const body = dialog.getByRole('region', { name: 'Rule settings' });
            const addCondition = dialog.getByRole('button', { name: 'Add condition' });
            const save = dialog.getByRole('button', { name: 'Save', exact: true });
            await expect(dialog.getByLabel('Rule Name')).toHaveValue('Delete Inactive Torrents');
            await expect(addCondition).not.toBeInViewport();
            const footer = await save.boundingBox();

            if (mobile) {
                await swipe(page, body);
            } else {
                await body.hover();
                await page.mouse.wheel(0, 2500);
            }
            await expect.poll(() => body.evaluate(el => el.scrollTop)).toBeGreaterThan(100);
            await expect(addCondition).toBeInViewport({ ratio: 1 });
            expect(await save.boundingBox()).toEqual(footer);
            await addCondition.click();
            await expect(dialog.getByRole('group', { name: 'Condition 2' })).toBeVisible();

            if (!mobile) {
                await body.focus();
                await page.keyboard.press('Home');
                await expect.poll(() => body.evaluate(el => el.scrollTop)).toBe(0);
                await page.keyboard.press('PageDown');
                await expect.poll(() => body.evaluate(el => el.scrollTop)).toBeGreaterThan(100);
            }
            await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
            await expect(dialog).toBeHidden();
        });
    });
}

test('scrolls the custom theme editor and Escape rolls back its preview', async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 640 });
    await openTab(page, 'Themes');
    const color = () => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--bg-primary').trim());
    const original = await color();
    const customize = page.getByRole('button', { name: 'Customize Theme' });
    await customize.click();
    const dialog = page.getByRole('dialog', { name: 'Custom Theme Editor' });
    await dialog.locator('input[type=text]').first().fill('#162538');
    await expect.poll(color).toBe('#162538');
    await dialog.hover();
    await page.mouse.wheel(0, 2100);
    await expect.poll(() => dialog.evaluate(el => el.scrollTop)).toBeGreaterThan(100);
    await expect(dialog.getByRole('button', { name: 'Save Theme' })).toBeInViewport({ ratio: 1 });
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(customize).toBeFocused();
    await expect.poll(color).toBe(original);
});

test('finishes rendering the latest status sort after rapid changes', async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const torrents = Array.from({ length: 62 }, (_, index) => ({
        id: index + 1, name: `Sort fixture ${index}`, hash: `sort-${index}`, auth_id: 'fixture',
        size: 1000, active: true, created_at: timestamp, updated_at: timestamp,
        download_state: index % 2 ? 'downloading' : 'cached', progress: index % 2 ? 0.34 : 1,
        download_speed: 1000, upload_speed: 1, eta: 10, download_present: false,
        download_finished: false, files: [], server: 0, seats: 0, seeds: 2, peers: 2,
        ratio: 0, torrent_file: false, availability: 1, total_uploaded: 1,
        total_downloaded: 200, cached: false, owner: 'fixture', seed_torrent: false,
        allow_zipped: true, long_term_seeding: false, private: false,
    }));
    await page.route('**/torrents/mylist?*', route => route.fulfill({
        json: { success: true, detail: 'Sort fixture', data: torrents },
    }));
    await page.reload({ waitUntil: 'networkidle' });

    const pagination = page.getByRole('navigation', { name: 'Download pages' });
    await pagination.getByRole('button', { name: 'Next page' }).click();
    await expect(pagination.getByRole('status')).toHaveText('51–62 of 62 downloads');
    const table = page.getByRole('table');
    const statusSort = table.getByRole('button', { name: /^Status/ });
    const body = table.locator('tbody');
    const rowStatus = body.getByRole('row').first().getByRole('cell').nth(4);

    await statusSort.click();
    await expect(pagination.getByRole('status')).toHaveText('1–50 of 62 downloads');
    await expect(rowStatus).toHaveText('Downloading');
    await statusSort.dblclick();
    await expect(body).toHaveAttribute('aria-busy', 'false');
    await expect(body.getByRole('row')).toHaveCount(50);
    await expect(rowStatus).toHaveText('Downloading');

    await statusSort.click();
    await expect(body).toHaveAttribute('aria-busy', 'false');
    await expect(body.getByRole('row')).toHaveCount(50);
    await expect(rowStatus).toHaveText('Cached');
});
