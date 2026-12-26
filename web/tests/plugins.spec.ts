// The example plugin, from reading its description to removing it. Stands on its own, so that
// it can run by itself as well as after the rest.
import { spawn, type ChildProcess } from 'node:child_process';
import AxeBuilder from '@axe-core/playwright';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const PASSWORD = 'correct horse battery';
const example = join(import.meta.dirname, '../../examples/plugins/shelf-folder/plugin.mjs');

let data: string;
let plugin: ChildProcess;
let address: string;

test.beforeAll(async () => {
	data = mkdtempSync(join(tmpdir(), 'shelfphonic-plugin-'));
	mkdirSync(join(data, 'books'));
	mkdirSync(join(data, 'inbox'));
	// A book the plugin holds as storage. A PDF has only the names it is filed under.
	mkdirSync(join(data, 'shelf', 'Ann Author'), { recursive: true });
	writeFileSync(join(data, 'shelf', 'Ann Author', 'Tide Tables.pdf'), '%PDF-1.4 nothing');
	writeFileSync(
		join(data, 'records.json'),
		JSON.stringify([
			{ id: 'f', title: 'Frankenstein', authors: ['Mary Shelley'], genres: ['Science fiction'] },
			{
				id: 't',
				title: 'Tide Tables',
				authors: ['Ann Author'],
				description: 'When the sea comes in.'
			}
		])
	);
	plugin = spawn(process.execPath, [example], {
		env: { ...process.env, PLUGIN_DATA: data, PLUGIN_PORT: '0', PLUGIN_HOST: '127.0.0.1' },
		stdio: ['ignore', 'pipe', 'inherit']
	});
	const line = await new Promise<string>((ready, fail) => {
		plugin.stdout?.once('data', (chunk) => ready(String(chunk)));
		plugin.once('error', fail);
	});
	address = `http://127.0.0.1:${line.trim().split(' ').at(-1)}`;
});

test.afterAll(() => {
	plugin?.kill();
	rmSync(data, { recursive: true, force: true });
});

/** A server with its administrator and at least one scanned library, however it was left. */
async function prepared(request: APIRequestContext) {
	const account = { username: 'admin', password: PASSWORD };
	const status = await (await request.get('/api/v1/setup')).json();
	if (status.needs_setup) await request.post('/api/v1/setup', { data: account });
	const session = await (
		await request.post('/api/v1/auth/login', { data: { ...account, token_delivery: 'body' } })
	).json();
	const headers = { authorization: `Bearer ${session.access_token}` };
	const libraries = await (await request.get('/api/v1/libraries', { headers })).json();
	if (libraries.length === 0) {
		const media = readFileSync(join(import.meta.dirname, '.media-path'), 'utf8');
		await request.post('/api/v1/libraries', {
			headers,
			data: { name: 'Classics', paths: [media] }
		});
	}
	await expect
		.poll(async () => {
			const works = await (await request.get('/api/v1/works?q=Frankenstein', { headers })).json();
			return works.total;
		})
		.toBeGreaterThan(0);
	return headers;
}

/** Fails on accessibility violations, in both themes. */
async function accessible(page: Page) {
	for (const theme of ['dark', 'light']) {
		await page.evaluate((t) => (document.documentElement.dataset.theme = t), theme);
		await page.screenshot({ path: test.info().outputPath(`plugins-${theme}.png`), fullPage: true });
		const { violations } = await new AxeBuilder({ page }).analyze();
		expect(violations.map((v) => [v.id, v.nodes.map((n) => n.target)])).toEqual([]);
	}
}

test('installs a plugin, uses it and removes it', async ({ page, request }) => {
	page.on('pageerror', (error) => {
		throw error;
	});
	const headers = await prepared(request);
	await page.goto('/login');
	await page.getByLabel('Username').fill('admin');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByRole('navigation', { name: 'Main' })).toBeVisible();

	await page.goto('/settings/plugins');
	await page.getByLabel('Plugin address').fill(address);
	await page.getByRole('button', { name: 'Read description' }).click();
	const card = page.getByRole('list', { name: 'Plugins' }).getByRole('listitem').first();
	await expect(card).toContainText('Waiting for approval');
	await expect(card).toContainText('Ask for a library to be scanned');
	await expect(card.getByRole('button', { name: 'Run now: Shelf folder' })).toHaveCount(0);
	await accessible(page);

	await card.getByRole('button', { name: 'Approve Shelf folder' }).click();
	const secret = card.getByText(/^plsec_/);
	await expect(secret).toBeVisible();
	writeFileSync(join(data, 'secret'), (await secret.textContent()) ?? '');
	await card.getByRole('button', { name: 'Done' }).click();
	await card.getByRole('button', { name: 'Send test to Shelf folder' }).click();
	await expect(card).toContainText('Shelf folder answered.');

	await card.getByLabel('Library to scan when the inbox changes').fill('Nowhere');
	await card.getByRole('button', { name: 'Save settings' }).click();
	await expect(card.getByRole('status').filter({ hasText: 'Saved.' })).toBeVisible();
	await card.getByRole('button', { name: 'Run now: Shelf folder' }).click();
	await expect(card.getByRole('alert')).toContainText('There is no library called Nowhere');

	const downloading = page.waitForEvent('download');
	await card.getByRole('button', { name: 'Download catalogue.csv from Shelf folder' }).click();
	const download = await downloading;
	expect(download.suggestedFilename()).toBe('catalogue.csv');
	expect(readFileSync(await download.path(), 'utf8')).toMatch(
		/Frankenstein(: [^,]*)?,Mary Shelley/
	);

	await card.getByLabel('File for Shelf folder').setInputFiles({
		name: 'Wanted.csv',
		mimeType: 'text/csv',
		buffer: Buffer.from('Title,Author\nFrankenstein,Mary Shelley\nDune,Frank Herbert\n')
	});
	await card.getByRole('button', { name: 'Read file' }).click();
	await expect(card).toContainText('1 of 2 books are here');
	await card.getByRole('button', { name: /^Make a playlist in / }).click();
	await expect(card.getByRole('link', { name: /^Open the playlist in / })).toBeVisible();
	await accessible(page);

	await page.goto('/library');
	await page.getByRole('link', { name: 'Frankenstein' }).first().click();
	await page.getByRole('link', { name: /Edit/ }).click();
	await expect(page.getByRole('heading', { name: 'Look up details' })).toBeVisible();
	const source = page.getByLabel('Look in');
	if (await source.count()) await source.selectOption({ label: 'Shelf folder' });
	await page.getByRole('button', { name: 'Search Shelf folder' }).click();
	await page.getByRole('button', { name: 'Compare' }).click();
	await page.getByRole('checkbox', { name: /Genres/ }).check();
	await page.getByRole('button', { name: 'Use chosen details' }).click();
	await expect(page.getByText('Details updated.')).toBeVisible();

	await page.goto('/settings/libraries');
	await page.getByLabel('Name', { exact: true }).fill('From the shelf');
	await page.getByRole('radio', { name: 'From a storage plugin' }).check();
	await accessible(page);
	await page.getByRole('button', { name: 'Add and scan' }).click();
	await expect(page).toHaveURL(/\/activity$/);
	await expect
		.poll(async () => {
			const works = await (await request.get('/api/v1/works?q=Tide', { headers })).json();
			return works.total;
		})
		.toBeGreaterThan(0);

	await page.goto('/match');
	await expect(page.getByRole('heading', { name: 'Choose books' })).toBeVisible();
	// There is a choice only while another source is on.
	const asked = page.getByLabel('Look in');
	if (await asked.count()) await asked.selectOption({ label: 'Shelf folder' });
	await expect(page.getByText('are sent to Shelf folder')).toBeVisible();
	await expect(page.getByLabel('Use certain matches without asking')).toHaveCount(0);
	await page.getByLabel('Library to look up').selectOption({ label: 'From the shelf' });
	await accessible(page);
	await page.getByRole('button', { name: 'Look up books missing details' }).click();
	const compare = page.locator('summary', { hasText: 'Compare and choose' });
	// The book's name is a word of its own to a screen reader.
	await expect(compare).toHaveText('Compare and choose Tide Tables');
	await compare.click();
	await page.getByRole('button', { name: 'Use chosen details' }).click();
	await expect(page.getByText('Updated “Tide Tables”.')).toBeVisible();
	await page.getByRole('button', { name: 'Discard this lookup' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Discard' }).click();

	// The library goes before the plugin that holds it can.
	await page.goto('/settings/plugins');
	await card.getByRole('button', { name: 'Remove Shelf folder' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Remove' }).click();
	await expect(card.getByRole('alert')).toContainText('Books are read from it');
	await page.goto('/settings/libraries');
	const shelf = page
		.locator('section')
		.filter({ has: page.getByRole('heading', { name: 'From the shelf' }) });
	await shelf.getByText('Options').click();
	await shelf.getByRole('button', { name: 'Delete library' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Delete library' }).click();
	await expect(shelf).toHaveCount(0);

	await page.goto('/settings/plugins');
	await card.getByRole('button', { name: 'Remove Shelf folder' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Remove' }).click();
	await expect(page.getByText('None.')).toBeVisible();
});
