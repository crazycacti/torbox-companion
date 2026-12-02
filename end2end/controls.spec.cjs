const { test, expect } = require('@playwright/test');

const origin = process.env.TORBOX_TEST_URL || 'http://127.0.0.1:3000';
const timestamp = '2025-01-01T00:00:00Z';
const user = {
    id: 1, auth_id: 'fixture', created_at: timestamp, updated_at: timestamp, plan: 1,
    total_downloaded: 0, customer: '', is_subscribed: true, premium_expires_at: timestamp,
    cooldown_until: timestamp, email: 'fixture@example.test', user_referral: '', base_email: '',
    total_bytes_downloaded: 0, total_bytes_uploaded: 0, torrents_downloaded: 0,
    web_downloads_downloaded: 0, usenet_downloads_downloaded: 0, additional_concurrent_slots: 0,
    long_term_seeding: false, long_term_storage: false, is_vendor: false, purchases_referred: 0,
};
if (process.env.PLAYWRIGHT_CHROMIUM_CHANNEL) test.use({ channel: process.env.PLAYWRIGHT_CHROMIUM_CHANNEL });

async function dashboard(page) {
    await page.route(origin + '/api/**', route => {
        const path = new URL(route.request().url()).pathname;
        const data = path.endsWith('/user/me') ? user : [];
        return route.fulfill({ json: { success: true, detail: 'fixture', data } });
    });
    await page.addInitScript(() => localStorage.setItem('api_key', 'controls-regression-fixture'));
    await page.goto(origin + '/dashboard', { waitUntil: 'networkidle' });
}

async function openRules(page, mobile) {
    if (mobile) await page.getByRole('button', { name: 'Toggle menu' }).tap();
    await page.getByRole(mobile ? 'button' : 'tab', { name: 'Automations', exact: true }).click();
    await page.getByRole('button', { name: /Create Rule/ }).click();
    return page.getByRole('dialog', { name: 'Create Automation Rule' });
}

async function choose(page, trigger, name, option, mobile) {
    if (mobile) await trigger.tap();
    else await trigger.click();
    const list = page.getByRole('listbox', { name, exact: true });
    await expect(list).toBeVisible();
    const viewport = page.viewportSize();
    const box = await list.boundingBox();
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.y).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(viewport.width + 1);
    expect(box.y + box.height).toBeLessThanOrEqual(viewport.height + 1);
    const item = list.getByRole('option', { name: option, exact: true });
    if (mobile) await item.tap();
    else await item.click();
    await expect(trigger).toContainText(option);
    await expect(list).toBeHidden();
}

for (const mobile of [false, true]) {
    test.describe(mobile ? 'Phone' : 'Desktop', () => {
        test.use({ viewport: { width: mobile ? 360 : 1280, height: 720 }, hasTouch: mobile, isMobile: mobile });
        test('uses custom rule selectors and a centered switch', async ({ page }) => {
            await dashboard(page);
            const dialog = await openRules(page, mobile);
            const toggle = dialog.getByRole('switch', { name: 'Enable this rule' });
            const endpoints = async () => toggle.evaluate(input => {
                const track = input.nextElementSibling.getBoundingClientRect();
                const thumb = input.nextElementSibling.firstElementChild.getBoundingClientRect();
                return {
                    verticalError: Math.abs(track.top + track.height / 2 - thumb.top - thumb.height / 2),
                    leftGap: thumb.left - track.left,
                    rightGap: track.right - thumb.right,
                    target: input.getBoundingClientRect().height,
                };
            });

            await expect(toggle).toBeChecked();
            const on = await endpoints();
            expect(on.target).toBeGreaterThanOrEqual(44);
            expect(on.verticalError).toBeLessThan(1);
            if (mobile) await toggle.tap();
            else await toggle.press('Space');
            await expect(toggle).not.toBeChecked();
            await expect.poll(async () => (await endpoints()).leftGap).toBeLessThan(8);
            await toggle.evaluate(async input => {
                const thumb = input.nextElementSibling.firstElementChild;
                await Promise.all(thumb.getAnimations().map(animation => animation.finished));
            });
            const off = await endpoints();
            expect(off.verticalError).toBeLessThan(1);
            expect(Math.abs(off.leftGap - on.rightGap)).toBeLessThan(1);

            const ruleField = label => dialog.getByRole('combobox', { name: label, exact: true });
            await choose(page, ruleField('Trigger type'), 'Trigger type', 'Cron Expression', mobile);
            await expect(dialog.getByPlaceholder('0 0 * * * *')).toBeVisible();
            await choose(page, ruleField('Action'), 'Action', 'Delete Usenet download', mobile);
            const kind = ruleField('Condition type');
            if (mobile) await kind.tap();
            else await kind.click();
            const kinds = page.getByRole('listbox', { name: 'Condition type' });
            await expect(kinds.getByRole('option', { name: 'Seeding Time (hours)', exact: true })).toBeDisabled();
            const age = kinds.getByRole('option', { name: 'Age (hours)', exact: true });
            if (mobile) await age.tap();
            else await age.click();
            await expect(kind).toContainText('Age (hours)');

            const operator = ruleField('Operator');
            if (mobile) {
                await choose(page, operator, 'Operator', 'Equal (=)', true);
            } else {
                await operator.press('ArrowDown');
                const list = page.getByRole('listbox', { name: 'Operator' });
                await expect(list).toBeVisible();
                await operator.press('End');
                await operator.press('Enter');
                await expect(operator).toContainText('Equal (=)');
                await operator.press('Space');
                await expect(list).toBeVisible();
                await operator.press('Escape');
                await expect(list).toBeHidden();
                await expect(dialog).toBeVisible();
                await expect(operator).toBeFocused();
            }
            await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
            await expect(dialog).toBeHidden();
            await page.getByRole('button', { name: /Create Rule/ }).click();
            await expect(ruleField('Trigger type')).toContainText('Interval (minutes)');
            await expect(ruleField('Action')).toContainText('Stop Seeding');
            await expect(ruleField('Operator')).toContainText('Greater than (>)');
            await expect(toggle).toBeChecked();
        });
    });
}

test('submits the documented seeding value from the themed upload picker', async ({ page }) => {
    await dashboard(page);
    await page.getByRole('button', { name: 'Toggle upload panel' }).click();
    const trigger = page.getByRole('combobox', { name: 'Seeding', exact: true });
    await expect(trigger).toContainText('Automatic');
    await choose(page, trigger, 'Seeding', 'Don’t seed', false);
    await page.getByPlaceholder('magnet:?xt=urn:btih:...').fill('magnet:?xt=urn:btih:fixture');
    const upload = page.waitForRequest(request => request.url().endsWith('/asynccreatetorrent'));
    await page.getByRole('button', { name: 'Upload', exact: true }).click();
    expect((await upload).postData()).toMatch(/name="seed"\r\n\r\n3\r\n/);
});

test('shows a saved-rule warning and preserves the switch when a running rule is busy', async ({ page }) => {
    await dashboard(page);
    const warning = 'The rule was saved. Scheduling will be retried.';
    const busy = 'This rule is running. Try again when it finishes.';
    let saved;
    await page.route('**/api/automation/**', route => {
        const request = route.request();
        const method = request.method();
        const pathname = new URL(request.url()).pathname;
        if (method === 'POST' && pathname.endsWith('/rules')) {
            saved = { ...request.postDataJSON(), id: 5, api_key_hash: 'fixture' };
            return route.fulfill({ json: { success: true, data: saved, error: warning } });
        }
        if (method === 'PUT' && pathname.endsWith('/rules/5')) {
            return route.fulfill({ status: 409, json: { success: false, data: null, error: busy } });
        }
        const data = pathname.endsWith('/rules') ? (saved ? [saved] : []) : [];
        return route.fulfill({ json: { success: true, data } });
    });
    const dialog = await openRules(page, false);
    await dialog.getByLabel('Rule Name').fill('Busy-rule fixture');
    await dialog.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(dialog).toBeHidden();
    await expect(page.getByText(warning, { exact: true })).toBeVisible();
    const toggle = page.getByRole('switch', { name: 'Enable rule' });
    await expect(toggle).toBeChecked();
    await toggle.press('Space');
    await expect(page.getByText(busy, { exact: true })).toBeVisible();
    await expect(toggle).toBeChecked();
});

test('changes audio and subtitles through the same player picker', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 720 });
    await page.route('https://cdn.jsdelivr.net/**', route => route.abort());
    await page.addInitScript(() => {
        window.Hls = class {
            static isSupported() { return true; }
            static Events = {};
            loadSource() {}
            attachMedia() {}
            on() {}
        };
    });
    const metadata = {
        audios: [
            { language_full: 'English', language: 'eng', channels: 2 },
            { language_full: 'Dutch', language: 'dut', channels: 2 },
            ...Array.from({ length: 12 }, (_, i) => ({ language_full: 'Track ' + i, channels: 2 })),
        ],
        subtitles: [{ language_full: 'English', title: 'Captions' }],
    };
    const query = new URLSearchParams({ url: 'https://media.example.test/fixture.m3u8', metadata: JSON.stringify(metadata) });
    await page.goto(origin + '/stream?' + query, { waitUntil: 'networkidle' });
    await page.locator('#player-container').hover();
    await page.getByRole('button', { name: 'Settings', exact: true }).click();

    const audio = page.getByRole('combobox', { name: 'Audio track', exact: true });
    await expect(audio).toContainText('English (2ch)');
    const player = page.locator('#video-player');
    const volume = await player.evaluate(video => video.volume);
    await audio.click();
    const list = page.getByRole('listbox', { name: 'Audio track', exact: true });
    await list.hover();
    await page.mouse.wheel(0, 320);
    await expect.poll(() => list.evaluate(menu => menu.scrollTop)).toBeGreaterThan(0);
    expect(await player.evaluate(video => video.volume)).toBe(volume);
    await audio.press('Escape');
    await choose(page, audio, 'Audio track', 'Dutch (2ch)', false);
    await expect(page.locator('#audio-track-settings')).toHaveValue('1');

    const subtitles = page.getByRole('combobox', { name: 'Subtitles', exact: true });
    await choose(page, subtitles, 'Subtitles', 'None', false);
    await expect(page.locator('#subtitle-track-settings')).toHaveValue('');
});

test('keeps native choices usable when the picker script is unavailable', async ({ page }) => {
    await page.route('**/select-control.js', route => route.abort());
    await dashboard(page);
    const dialog = await openRules(page, false);
    const trigger = dialog.getByRole('combobox', { name: 'Trigger type', exact: true });
    await trigger.selectOption('cron');
    await expect(dialog.getByPlaceholder('0 0 * * * *')).toBeVisible();
});
