import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const PASSWORD = 'correct horse battery';
const media = () => readFileSync(join(import.meta.dirname, '.media-path'), 'utf8');

/** Fails on accessibility violations, in both themes. Keeps a picture of each. */
async function accessible(page: Page) {
	await expect(page.getByRole('heading', { level: 1 })).toBeAttached();
	const name = new URL(page.url()).pathname.replace(/[^a-z]+/g, '-');
	for (const theme of ['dark', 'light']) {
		await page.evaluate((t) => (document.documentElement.dataset.theme = t), theme);
		await page.screenshot({ path: test.info().outputPath(`${name}-${theme}.png`), fullPage: true });
		const { violations } = await new AxeBuilder({ page }).analyze();
		expect(violations.map((v) => [v.id, v.nodes.map((n) => n.target)])).toEqual([]);
	}
}

async function signIn(page: Page, username: string) {
	await page.goto('/login');
	await page.getByLabel('Username').fill(username);
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByRole('navigation', { name: 'Main' })).toBeVisible();
}

test.describe.configure({ mode: 'serial' });

// A blocked script or style means the content security policy and the build disagree.
test.beforeEach(({ page }) => {
	page.on('console', (message) => {
		if (message.type() === 'error' && /Content Security Policy/.test(message.text())) {
			throw new Error(message.text());
		}
	});
	page.on('pageerror', (error) => {
		throw error;
	});
});

test('sets up the server and scans a library', async ({ page }) => {
	await page.goto('/');
	await expect(page).toHaveURL('/setup');
	await accessible(page);
	await page.getByLabel('Username').fill('admin');
	await page.getByLabel('Password').fill('short');
	await page.getByRole('button', { name: 'Create account' }).click();
	await expect(page).toHaveURL('/setup');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Create account' }).click();

	await expect(page).toHaveURL('/settings/libraries');
	await page.getByLabel('Name').fill('Classics');
	await page.getByLabel('Folder', { exact: true }).fill(join(media(), 'nowhere'));
	await page.getByRole('button', { name: 'Add and scan' }).click();
	await expect(page.getByRole('alert')).toContainText("can't open the folder");
	await page.getByLabel('Folder', { exact: true }).fill(media());
	await page.getByRole('button', { name: 'Add and scan' }).click();

	await expect(page).toHaveURL('/activity');
	await expect(page.getByText('6 books added.')).toBeVisible({ timeout: 20_000 });
	await accessible(page);
});

test('browses, searches and filters', async ({ page }) => {
	await signIn(page, 'admin');
	await expect(page.getByRole('heading', { name: 'Recently added' })).toBeVisible();
	const recent = page.getByRole('list', { name: 'Recently added' });
	await expect(recent.getByRole('link', { name: /Frankenstein/ })).toBeVisible();
	await expect(page.getByRole('link', { name: 'Classics 6' })).toBeVisible();
	await accessible(page);

	await page.keyboard.press('Control+k');
	await expect(page.getByLabel('Search your books')).toBeFocused();
	await page.getByLabel('Search your books').fill('bronte');
	await page.getByLabel('Search your books').press('Enter');
	await expect(page.getByRole('heading', { name: 'Results for “bronte”' })).toBeVisible();
	await expect(page.getByRole('link', { name: /Wuthering Heights/ })).toBeVisible();
	await expect(page.getByRole('status')).toHaveText('1 book');

	await page.getByRole('button', { name: 'Sidebar' }).click();
	await expect(page.getByRole('navigation', { name: 'Main' })).toBeHidden();
	await page.reload();
	await expect(page.getByRole('navigation', { name: 'Main' })).toBeHidden();
	await page.getByRole('button', { name: 'Sidebar' }).click();

	await page.goto('/library');
	await page.getByLabel('Format').selectOption('ebook');
	await expect(page.getByRole('status')).toHaveText('3 books');
	await page.goBack();
	await expect(page.getByRole('status')).toHaveText('6 books');
	await accessible(page);

	await page.getByRole('link', { name: 'Series' }).click();
	await page.getByRole('link', { name: /Scientific Romances/ }).click();
	await expect(page.getByText('Book 1')).toBeVisible();
	await page.getByRole('link', { name: 'Authors' }).click();
	await expect(page.getByRole('link', { name: /Jules Verne/ })).toBeVisible();
	await accessible(page);
});

test('shows and corrects a book', async ({ page }) => {
	await signIn(page, 'admin');
	await page
		.getByRole('list', { name: 'Recently added' })
		.getByRole('link', { name: /Frankenstein/ })
		.click();
	await expect(page.getByRole('heading', { name: 'Frankenstein' })).toBeVisible();
	await expect(page.getByRole('link', { name: 'Dan Stevens' })).toBeVisible();
	const image = page.locator('article img');
	await expect
		.poll(() => image.evaluate((i: HTMLImageElement) => i.naturalWidth))
		.toBeGreaterThan(0);
	const download = page.waitForEvent('download');
	await page.getByRole('link', { name: 'Download Frankenstein.m4b' }).click();
	expect((await download).suggestedFilename()).toBe('Frankenstein.m4b');
	await accessible(page);

	await page.getByRole('link', { name: 'Edit details' }).click();
	await page.getByLabel('Subtitle').fill('The Modern Prometheus');
	await page.getByRole('button', { name: 'Add to a series' }).click();
	await page.getByLabel('Series name').fill('Gothic Classics');
	await page.getByLabel('Number in').fill('2');
	await accessible(page);
	await page.getByRole('button', { name: 'Save changes' }).click();
	await expect(page.getByText('The Modern Prometheus')).toBeVisible();
	await expect(page.getByText('Book 2 of')).toBeVisible();

	await page.getByRole('link', { name: 'Edit details' }).click();
	await expect(page.getByText('Scans leave these alone: series, subtitle.')).toBeVisible();
});

test('gives people only what they are allowed', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/settings/people');
	await page.getByRole('button', { name: 'Add a person' }).click();
	await page.getByLabel('Username').fill('reader');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByLabel(/See every library/).uncheck();
	await expect(page.getByLabel('Classics')).toBeVisible();
	await accessible(page);
	await page.getByRole('button', { name: 'Create account' }).click();
	await expect(page.getByRole('heading', { name: 'reader' })).toBeVisible();

	await page.goto('/settings');
	await accessible(page);
	await page.getByRole('button', { name: 'Sign out' }).first().click();
	await expect(page).toHaveURL('/login');
	await signIn(page, 'reader');
	await expect(page.getByRole('heading', { name: 'Nothing is shared with you yet' })).toBeVisible();
	await expect(page.getByRole('link', { name: 'Activity' })).toHaveCount(0);
});

test('works on a phone and by keyboard', async ({ page }) => {
	await page.setViewportSize({ width: 375, height: 740 });
	await signIn(page, 'admin');
	for (const path of ['/', '/library', '/series', '/authors', '/settings/libraries', '/activity']) {
		await page.goto(path);
		await expect(page.getByRole('main')).toBeVisible();
		const overflow = await page.evaluate(
			() => document.documentElement.scrollWidth - document.documentElement.clientWidth
		);
		expect(overflow, `${path} scrolls sideways`).toBeLessThanOrEqual(0);
		await accessible(page);
	}
	await page.goto('/');
	await expect(page.getByRole('heading', { name: 'Recently added' })).toBeVisible();
	await expect(page.getByRole('button', { name: 'Sidebar' })).toBeHidden();
	await page.keyboard.press('Tab');
	await expect(page.getByRole('link', { name: 'Skip to content' })).toBeFocused();
});
