import { execFileSync } from 'node:child_process';
import { createHash, createHmac } from 'node:crypto';
import AxeBuilder from '@axe-core/playwright';
import {
	expect,
	request as requests,
	test,
	type APIRequestContext,
	type Page
} from '@playwright/test';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { createServer as createTcpServer } from 'node:net';
import { tmpdir } from 'node:os';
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

/** How far the page can be scrolled sideways. */
const sideways = (page: Page) =>
	page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);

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
	// A bucket on a private address needs the administrator's say.
	await page.getByLabel('In an S3 bucket').check();
	await page.getByLabel('Server address').fill('http://192.168.1.10:9000');
	await page.getByLabel('Bucket', { exact: true }).fill('books');
	await page.getByLabel('Access key').fill('someone');
	await page.getByLabel('Secret key').fill('something');
	await accessible(page);
	await page.getByRole('button', { name: 'Add and scan' }).click();
	await expect(page.getByRole('alert')).toContainText("isn't allowed");
	await page.getByLabel('On this server').check();
	await page.getByLabel('Folder', { exact: true }).fill(media());
	await page.getByRole('button', { name: 'Add and scan' }).click();

	await expect(page).toHaveURL('/activity');
	await expect(page.getByText('7 books added.')).toBeVisible({ timeout: 20_000 });
	await accessible(page);
});

test('browses, searches and filters', async ({ page }) => {
	await signIn(page, 'admin');
	await expect(page.getByRole('heading', { name: 'Recently added' })).toBeVisible();
	const recent = page.getByRole('list', { name: 'Recently added' });
	await expect(recent.getByRole('link', { name: /Frankenstein/ })).toBeVisible();
	await expect(page.getByRole('link', { name: 'Classics 7' })).toBeVisible();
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
	await expect(page.getByRole('status')).toHaveText('7 books');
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

test('plays a book and remembers the place', async ({ page }) => {
	await signIn(page, 'admin');
	const recent = page.getByRole('list', { name: 'Recently added' });
	await recent.getByRole('link', { name: /Alice/ }).click();

	// All its files at once.
	await page.getByText('2 files').click();
	const zipped = page.waitForEvent('download');
	await page.getByRole('link', { name: 'Download all as one ZIP' }).click();
	const archive = await zipped;
	expect(archive.suggestedFilename()).toBe('Alice.zip');
	const bytes = readFileSync(await archive.path());
	// A ZIP ends with its index, which names both files.
	expect(bytes.includes('1.mp3') && bytes.includes('2.mp3')).toBe(true);
	expect(bytes.subarray(-22).readUInt32LE(0)).toBe(0x06054b50);
	await accessible(page);
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	const bar = page.getByRole('region', { name: 'Player' });
	const position = bar.getByLabel('Position');
	const seconds = async () => Number(await position.inputValue()) / 1000;
	await expect(bar.getByRole('button', { name: 'Pause' })).toBeVisible();
	await expect.poll(seconds).toBeGreaterThanOrEqual(1);
	await expect(bar).toContainText('The Rabbit-Hole');
	await accessible(page);

	// Playback carries on across files and across pages.
	await position.fill('38000');
	await expect(bar).toContainText('The Pool of Tears', { timeout: 10_000 });
	await expect.poll(seconds, { timeout: 20_000 }).toBeGreaterThanOrEqual(41);
	await page.getByRole('link', { name: 'Series' }).click();
	const before = await seconds();
	await expect.poll(seconds).toBeGreaterThan(before);

	await bar.getByRole('button', { name: 'Chapters', exact: true }).click();
	await accessible(page);
	await bar.getByRole('button', { name: /^The Rabbit-Hole/ }).click();
	await expect.poll(seconds).toBeLessThan(5);

	// The end of a chapter is somewhere to stop.
	await bar.getByLabel('Sleep timer').selectOption('chapter');
	await position.fill('38000');
	await expect(bar.getByRole('button', { name: 'Play', exact: true })).toBeVisible({
		timeout: 10_000
	});
	expect(await seconds()).toBeLessThanOrEqual(41);

	// Without a connection nothing is lost; it is sent once the server is back.
	const saves = '**/api/v1/editions/*/progress';
	await page.route(saves, (route) => route.abort());
	await position.fill('20000');
	await page.unroute(saves);
	await page.goto('/');
	await expect(page.getByRole('heading', { name: 'Continue listening' })).toBeVisible();
	await page.reload();
	await expect(page.getByText('25% heard').first()).toBeVisible();
	await accessible(page);
	await page.getByRole('button', { name: 'Continue' }).click();
	await expect.poll(seconds).toBeGreaterThanOrEqual(20);
	expect(await seconds()).toBeLessThan(30);

	await bar.getByRole('button', { name: 'Close player' }).click();
	await expect(bar).toBeHidden();
	await page.getByRole('link', { name: 'Open book' }).click();
	await page.getByRole('button', { name: 'Mark as finished' }).click();
	await expect(page.getByRole('button', { name: 'Listen again' })).toBeVisible();
	await page.getByRole('button', { name: 'Mark as not started' }).click();
	await expect(page.getByRole('button', { name: 'Listen', exact: true })).toBeVisible();
});

test('keeps a history of what was heard', async ({ page }) => {
	await signIn(page, 'admin');
	await page
		.getByRole('list', { name: 'Recently added' })
		.getByRole('link', { name: /Alice/ })
		.click();
	const reported = page.waitForResponse(
		(r) => r.request().method() === 'PUT' && r.url().includes('/api/v1/listening/')
	);
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	const bar = page.getByRole('region', { name: 'Player' });
	const position = bar.getByLabel('Position');
	await expect.poll(async () => Number(await position.inputValue())).toBeGreaterThanOrEqual(3000);
	await bar.getByRole('button', { name: 'Pause' }).click();
	expect((await reported).status()).toBe(204);
	await bar.getByRole('button', { name: 'Close player' }).click();

	await page.goto('/settings/listening');
	await expect(page.getByRole('heading', { name: /Today/ })).toBeVisible();
	await expect(page.getByRole('link', { name: /Alice.*Chrome on/ }).first()).toBeVisible();
	await accessible(page);
	await page.setViewportSize({ width: 375, height: 740 });
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	await accessible(page);

	await page.goto('/');
	await page.getByRole('link', { name: 'Listening history' }).click();
	await page.getByRole('link', { name: /Alice/ }).first().click();
	await page.getByRole('button', { name: 'Mark as not started' }).click();
	await expect(page.getByRole('button', { name: 'Listen', exact: true })).toBeVisible();
});

test('keeps bookmarks and returns to them', async ({ page }) => {
	await signIn(page, 'admin');
	await page
		.getByRole('list', { name: 'Recently added' })
		.getByRole('link', { name: /Alice/ })
		.click();
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	const bar = page.getByRole('region', { name: 'Player' });
	const position = bar.getByLabel('Position');
	const seconds = async () => Number(await position.inputValue()) / 1000;
	await bar.getByRole('button', { name: 'Pause' }).click();
	await position.fill('20000');

	await bar.getByRole('button', { name: 'Bookmarks' }).click();
	const name = page.getByLabel('Name for 0:20');
	await expect(name).toHaveValue('The Rabbit-Hole');
	await name.fill('The bottle');
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	const marks = page.getByRole('list', { name: 'Saved bookmarks' }).getByRole('listitem');
	await expect(marks).toHaveText([/The bottle.*0:20/]);
	await accessible(page);

	await page.getByRole('button', { name: 'Rename The bottle' }).click();
	await page.getByLabel('New name').fill('Drink me');
	await page.getByLabel('New name').press('Enter');
	await expect(page.getByRole('button', { name: 'Rename Drink me' })).toBeFocused();
	await page.keyboard.press('Escape');

	await position.fill('50000');
	await bar.getByRole('button', { name: 'Bookmarks' }).click();
	await page.getByRole('button', { name: /^Drink me/ }).click();
	await expect(page.getByRole('list', { name: 'Saved bookmarks' })).toBeHidden();
	await expect.poll(seconds).toBe(20);

	// Also within reach on a phone.
	await page.setViewportSize({ width: 375, height: 740 });
	await bar.getByRole('button', { name: 'More controls' }).click();
	await bar.getByRole('button', { name: 'Bookmarks' }).click();
	await accessible(page);
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	const panel = page.getByRole('heading', { name: 'Bookmarks' }).locator('..');
	expect((await panel.boundingBox())?.x).toBeGreaterThanOrEqual(0);
	await page.getByRole('button', { name: 'Remove Drink me' }).click();
	await expect(page.getByText('No bookmarks in this recording yet.')).toBeVisible();
	await page.keyboard.press('Escape');
	await bar.getByRole('button', { name: 'Close player' }).click();
	await page.getByRole('button', { name: 'Mark as not started' }).click();
	await expect(page.getByRole('button', { name: 'Listen', exact: true })).toBeVisible();
});

test('follows what another device did while this one was paused', async ({ page }) => {
	await page.clock.install();
	await signIn(page, 'admin');
	await page
		.getByRole('list', { name: 'Recently added' })
		.getByRole('link', { name: /Alice/ })
		.click();
	const saved = page.waitForResponse(
		(r) => r.request().method() === 'PUT' && r.url().endsWith('/progress')
	);
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	const bar = page.getByRole('region', { name: 'Player' });
	await bar.getByRole('button', { name: 'Pause' }).click();
	const request = (await saved).request();
	await page.request.put(request.url(), {
		headers: { authorization: (await request.allHeaders())['authorization'] ?? '' },
		data: { position_ms: 60_000 }
	});
	await page.clock.fastForward('02:00');
	await bar.getByRole('button', { name: 'Play', exact: true }).click();
	const position = bar.getByLabel('Position');
	// There, less the few seconds that are stepped back after a pause.
	await expect.poll(async () => Number(await position.inputValue())).toBeGreaterThanOrEqual(55_000);
	await bar.getByRole('button', { name: 'Close player' }).click();
	await page.getByRole('button', { name: 'Mark as not started' }).click();
	await expect(page.getByRole('button', { name: 'Listen', exact: true })).toBeVisible();
});

test('converts what the browser cannot play, and says so when that fails too', async ({ page }) => {
	await signIn(page, 'admin');
	await page
		.getByRole('list', { name: 'Recently added' })
		.getByRole('link', { name: /Frankenstein/ })
		.click();
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	const again = page.getByRole('button', { name: 'Listen again' });
	await expect(again).toBeVisible(); // It lasts one second.
	await page.getByRole('button', { name: 'Close player' }).click();

	const unreadable = { contentType: 'audio/mp4', body: 'not really audio' };
	await page.route('**/stream', (route) => route.fulfill(unreadable));
	await page.getByRole('link', { name: 'Home', exact: true }).first().click();
	await page
		.getByRole('list', { name: 'Recently added' })
		.getByRole('link', { name: /Alice/ })
		.click();

	// Leaving while the server is asked about the file starts nothing.
	let release = () => {};
	const held = new Promise<void>((resolve) => (release = resolve));
	let asked = 0;
	page.on('request', (r) => void (r.url().includes('/converted') && asked++));
	const isProbe = (r: { headers(): Record<string, string> }) =>
		r.headers()['range'] === 'bytes=0-0';
	await page.route('**/stream', async (route) => {
		if (isProbe(route.request())) await held;
		await route.fulfill(unreadable);
	});
	const probe = page.waitForRequest(isProbe);
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	await probe;
	await page.getByRole('button', { name: 'Close player' }).click();
	const answered = page.waitForResponse((r) => isProbe(r.request()));
	release();
	await answered;
	await page.waitForTimeout(500);
	expect(asked).toBe(0);

	const converted = page.waitForRequest(/\/converted\?start_ms=/);
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	await converted;
	const bar = page.getByRole('region', { name: 'Player' });
	const position = bar.getByLabel('Position');
	const seconds = async () => Number(await position.inputValue()) / 1000;
	await expect.poll(seconds, { timeout: 15_000 }).toBeGreaterThanOrEqual(2);
	// Jumping asks for a new stream from there.
	const jumped = page.waitForRequest(/\/converted\?start_ms=10000$/);
	await position.fill('50000');
	await jumped;
	await expect.poll(seconds, { timeout: 15_000 }).toBeGreaterThanOrEqual(52);
	expect(await seconds()).toBeLessThan(62);
	// The end is not a place to convert from, and jumping there finishes the book.
	await position.fill('80000');
	await expect(page.getByRole('button', { name: 'Listen again' })).toBeVisible();
	await expect(bar.getByRole('alert')).toBeHidden();
	await bar.getByRole('button', { name: 'Close player' }).click();
	await page.getByRole('button', { name: 'Mark as not started' }).click();
	// Until then this page still offers to listen again, as the one being gone back to does.
	await expect(again).toBeHidden();

	await page.route('**/converted*', (route) => route.fulfill(unreadable));
	await page.goBack();
	await page.goBack();
	await expect(page.getByRole('heading', { level: 1, name: /Frankenstein/ })).toBeVisible();
	await again.click();
	await expect(bar.getByRole('alert')).toContainText("This browser can't play this M4B file");
	await expect(bar.getByRole('link', { name: 'Download it instead' })).toBeVisible();
	await accessible(page);
});

test('keeps playlists and plays them through', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/lists');
	await accessible(page);
	const open = async (title: RegExp) => {
		await page.goto('/library');
		await page.getByRole('link', { name: title }).first().click();
		await page.getByRole('button', { name: 'Add to a list' }).click();
	};
	const dialog = page.getByRole('dialog', { name: 'Add to a list' });

	// One second long, so what follows it starts almost at once.
	await open(/Frankenstein/);
	await dialog.getByLabel('New list').fill('Evenings');
	await dialog.getByRole('button', { name: 'Create and add' }).click();
	await expect(dialog.getByRole('checkbox', { name: 'Evenings' })).toBeChecked();
	await accessible(page);
	await dialog.getByRole('button', { name: 'Done' }).click();
	await open(/Alice/);
	await dialog.getByRole('checkbox', { name: 'Evenings' }).check();
	await expect(dialog.getByRole('status')).toHaveText('Added to Evenings.');
	await dialog.getByRole('button', { name: 'Done' }).click();

	await page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: 'Lists' }).click();
	await page.getByRole('link', { name: /Evenings/ }).click();
	const books = page.getByRole('list', { name: 'Books' }).getByRole('listitem');
	await expect(books).toHaveText([/Frankenstein/, /Alice/]);
	await page.getByRole('button', { name: /Move Alice.* up/ }).click();
	await expect(books).toHaveText([/Alice/, /Frankenstein/]);
	await expect(page.getByRole('button', { name: /Move Alice.* down/ })).toBeFocused();
	await page.getByRole('button', { name: /Move Alice.* down/ }).press('Enter');
	await expect(books).toHaveText([/Frankenstein/, /Alice/]);
	await accessible(page);

	await page.getByRole('button', { name: 'Play', exact: true }).click();
	const bar = page.getByRole('region', { name: 'Player' });
	await expect(bar).toContainText('Alice', { timeout: 10_000 });
	// Heard for a moment, so that there is a place to clear afterwards.
	await expect
		.poll(async () => Number(await bar.getByLabel('Position').inputValue()))
		.toBeGreaterThanOrEqual(1000);
	await bar.getByRole('button', { name: 'Close player' }).click();

	await page.getByRole('button', { name: 'Rename' }).click();
	await page.getByLabel('Name').fill('Nights');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('heading', { level: 1, name: 'Nights' })).toBeVisible();
	await page.getByRole('button', { name: /Take Frankenstein.* off/ }).click();
	await expect(books).toHaveCount(1);
	await page.setViewportSize({ width: 375, height: 740 });
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	await accessible(page);
	await page.getByRole('button', { name: 'Delete' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Delete' }).click();
	await expect(page).toHaveURL('/lists');
	await expect(page.getByRole('link', { name: /Nights/ })).toHaveCount(0);

	// Leave the books as they were found.
	for (const title of [/Frankenstein/, /Alice/]) {
		await page.goto('/library');
		await page.getByRole('link', { name: title }).first().click();
		await expect(page.getByRole('button', { name: /^(Listen|Continue)/ })).toBeVisible();
		const unstart = page.getByRole('button', { name: 'Mark as not started' });
		if (await unstart.isVisible()) await unstart.click();
		await expect(page.getByRole('button', { name: 'Listen', exact: true })).toBeVisible();
	}
});

test('shows statistics from what was really heard', async ({ page }) => {
	await signIn(page, 'admin');
	await page.getByRole('link', { name: 'Statistics' }).click();
	await expect(page).toHaveURL('/statistics');
	await expect(page.getByRole('heading', { level: 1, name: 'Statistics' })).toBeVisible();
	await expect(page.getByRole('heading', { name: 'Time listened' })).toBeVisible();
	await expect(page.getByRole('link', { name: 'Lewis Carroll' })).toBeVisible();
	await page.getByText('Show as a table').click();
	await expect(page.getByRole('table', { name: 'Time listened by day' })).toBeVisible();
	await page.getByRole('radio', { name: 'Months' }).focus();
	await page.keyboard.press('Space');
	await expect(page.getByText('Listened in the last 12 months')).toBeVisible();
	await accessible(page);
	await page.setViewportSize({ width: 360, height: 760 });
	const wider = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
	expect(wider).toBeLessThanOrEqual(0);
});

test('sets goals and shows how far along they are', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/statistics');
	const goals = page.getByRole('region', { name: 'Goals' });
	await goals.getByRole('button', { name: 'Set a goal' }).click();
	await goals.getByLabel('Books a year').fill('0');
	await goals.getByRole('button', { name: 'Save goals' }).click();
	await expect(goals.getByRole('alert')).toContainText('1 to 1,000');
	await goals.getByLabel('Books a year').fill('12');
	await goals.getByLabel('Minutes of listening a day').fill('600');
	await accessible(page);
	await goals.getByRole('button', { name: 'Save goals' }).press('Enter');
	await page.reload();
	// Nothing but what was recorded: no listening session here comes near ten hours.
	await expect(goals.getByText(/^\d+ of 600 minutes$/)).toBeVisible();
	await expect(goals.getByText('Reached on 0 of the last 7 days.')).toBeVisible();
	await expect(goals.getByRole('progressbar', { name: /^Books in \d{4}$/ })).toHaveAttribute(
		'max',
		'12'
	);
	await page.setViewportSize({ width: 320, height: 700 });
	expect(await sideways(page)).toBeLessThanOrEqual(0);
	await accessible(page);
	await goals.getByRole('button', { name: 'Change goals' }).click();
	await goals.getByLabel('Books a year').fill('');
	await goals.getByLabel('Minutes of listening a day').fill('');
	await goals.getByRole('button', { name: 'Save goals' }).click();
	await expect(goals.getByRole('button', { name: 'Set a goal' })).toBeVisible();
});

test('keeps a smart collection up to date by itself, and forgives typos', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/lists');
	await page.getByRole('link', { name: 'New smart collection' }).click();
	await expect(page.getByRole('heading', { level: 1 })).toHaveText('New smart collection');
	await page.getByLabel('Name').fill('Victorians');
	await page.getByLabel('Value, Rules, condition 1').fill('Lewis Carroll');
	await page.getByRole('button', { name: 'Show matches' }).click();
	await expect(page.getByText('1 book match')).toBeVisible();
	await page.getByRole('button', { name: 'Add a group' }).click();
	await page.getByLabel('Detail, group 1, condition 1').focus();
	await page.getByLabel('Detail, group 1, condition 1').selectOption('format');
	await expect(page.getByLabel('Detail, group 1, condition 1')).toBeFocused();
	await page.getByLabel('Match', { exact: true }).selectOption('any');
	await page.getByLabel('Value, group 1, condition 1').selectOption('ebook');
	await accessible(page);
	await page.getByRole('button', { name: 'Save' }).click();

	await expect(page.getByRole('heading', { level: 1 })).toHaveText('Victorians');
	await expect(page.getByText('Author is Lewis Carroll or (Format is Ebook)')).toBeVisible();
	const books = page.getByRole('list', { name: 'Books' });
	await expect(books.getByRole('link', { name: /Alice/ })).toBeVisible();
	await expect(books.getByRole('link', { name: /Dracula/ })).toBeVisible();
	await accessible(page);
	await page.getByRole('button', { name: 'Edit rules' }).click();
	await page.getByRole('button', { name: 'Remove group 1', exact: true }).click();
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(books.getByRole('link', { name: /Dracula/ })).toHaveCount(0);

	await page.goto('/lists');
	await expect(page.getByRole('link', { name: /Victorians/ })).toBeVisible();
	await accessible(page);

	await page.getByLabel('Search your books').fill('frankenstien');
	await page.getByLabel('Search your books').press('Enter');
	await expect(page.getByText('including similar spellings')).toBeVisible();
	await expect(page.getByRole('link', { name: /Frankenstein/ })).toBeVisible();
});

test('imports from Audiobookshelf after showing what would happen', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/settings/import');
	await accessible(page);
	const file = page.getByLabel('Backup file');
	const check = page.getByRole('button', { name: 'Check the backup' });
	await file.setInputFiles({
		name: 'x.audiobookshelf',
		mimeType: '',
		buffer: Buffer.from('nothing')
	});
	await check.click();
	await expect(page.getByRole('alert')).toContainText("isn't a backup from Audiobookshelf");

	await file.setInputFiles(join(import.meta.dirname, '.backup.audiobookshelf'));
	await check.click();
	await expect(page.getByText('Nothing has been imported yet.')).toBeVisible();
	await expect(page.getByText(/2 of 3 audiobooks found in Classics/)).toBeVisible();
	await page.getByText('1 book needs a look').click();
	await expect(page.getByText(/Not in your libraries here/)).toBeVisible();
	const root = page
		.getByRole('listitem')
		.filter({ has: page.getByRole('heading', { name: 'root' }) });
	await expect(root).toContainText('1 book in progress or finished, 1 bookmark. Administrator.');
	await accessible(page);
	await page.getByLabel('What to do with root').selectOption('Add to admin');
	await expect(root).not.toContainText('Administrator');
	await page.getByLabel('What to do with guest').selectOption('Skip');
	await expect(page.getByLabel('What to do with guest')).toBeEnabled();
	await page.getByRole('button', { name: 'Import', exact: true }).click();
	await expect(page.getByText('The import is finished.')).toBeVisible();
	await expect(root).toContainText('Added to admin');
	await accessible(page);

	await page.goto('/settings/people');
	await expect(page.getByRole('heading', { name: 'listener' })).toBeVisible();
	await expect(page.getByRole('heading', { name: 'guest' })).toHaveCount(0);
	await page.goto('/');
	await expect(page.getByRole('heading', { name: 'Continue listening' })).toBeVisible();
	await expect(page.getByText('63% heard').first()).toBeVisible();
	await page.getByRole('link', { name: 'Open book' }).click();
	await page.getByRole('button', { name: 'Mark as not started' }).click();
	await expect(page.getByRole('button', { name: 'Listen', exact: true })).toBeVisible();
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

test('holds an account to a last day, a number of streams and an age rating', async ({
	page,
	browser
}) => {
	const narrow = async () => {
		await page.setViewportSize({ width: 320, height: 800 });
		expect(await sideways(page)).toBeLessThanOrEqual(0);
		await accessible(page);
		await page.setViewportSize({ width: 1280, height: 720 });
	};
	const open = async (on: Page, title: RegExp) => {
		await on.goto('/library');
		await on.getByRole('main').getByRole('link', { name: title }).click();
		await expect(on.getByRole('heading', { level: 1 })).toHaveText(title);
	};
	const rate = async (title: RegExp, age: string) => {
		await open(page, title);
		await page.getByRole('link', { name: 'Edit details' }).click();
		await page.getByLabel('Age rating', { exact: true }).selectOption(age);
		await page.getByRole('button', { name: 'Save changes' }).click();
		await expect(page.getByRole('heading', { level: 1 })).toHaveText(title);
	};
	await signIn(page, 'admin');
	await rate(/Alice/, '6');
	await rate(/Frankenstein/, '16');
	await expect(page.getByText('Age rating: 16 and over')).toBeVisible();
	const tooOld = page.url();
	await page.getByRole('link', { name: 'Edit details' }).click();
	await narrow();

	await page.goto('/settings/people');
	await page.getByRole('button', { name: 'Add a person' }).click();
	await page.getByLabel('Username').fill('younger');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByLabel('Last day they can sign in').fill('2099-12-31');
	await page.getByLabel('Things played at once').fill('1');
	await page.getByLabel('Highest age rating they can see').selectOption('12');
	await expect(page.getByLabel('Also show books that have no age rating')).not.toBeChecked();
	await narrow();
	await page.getByRole('button', { name: 'Create account' }).click();
	const listed = page.getByRole('listitem').filter({ hasText: 'younger' });
	await expect(listed).toContainText('Last day 2099-12-31, 1 thing at once, age rating up to 12');

	const [first, second] = [await browser.newContext(), await browser.newContext()];
	const [one, two] = [await first.newPage(), await second.newPage()];
	for (const device of [one, two]) await signIn(device, 'younger');
	await one.goto('/library');
	await expect(one.getByRole('status')).toHaveText('1 book');
	await one.goto(tooOld);
	await expect(one.getByText('Age rating: 16 and over')).toHaveCount(0);
	await expect(one.getByRole('button', { name: 'Listen', exact: true })).toHaveCount(0);

	// One thing at a time, until the first is paused.
	const listen = async (on: Page) => {
		await open(on, /Alice/);
		await on.getByRole('button', { name: /^(Listen|Continue)/ }).click();
	};
	const bar = (on: Page) => on.getByRole('region', { name: 'Player' });
	await listen(one);
	await expect(bar(one).getByRole('button', { name: 'Pause' })).toBeVisible();
	await listen(two);
	await expect(bar(two)).toContainText('This account can play one thing at once');
	await bar(one).getByRole('button', { name: 'Pause' }).click();
	await bar(two).getByRole('button', { name: 'Play', exact: true }).click();
	await expect(bar(two).getByRole('button', { name: 'Pause' })).toBeVisible();
	await expect(bar(two)).not.toContainText('one thing at once');

	// The last day has passed: the sign-ins in hand are no use any more.
	await page.getByRole('button', { name: 'Edit younger' }).click();
	await page.getByLabel('Last day they can sign in').fill('2000-01-01');
	await page.getByRole('button', { name: 'Save changes' }).click();
	await expect(listed).toContainText('Ended 2000-01-01');
	await one.goto('/library');
	await expect(one).toHaveURL(/\/login/);
	await first.close();
	await second.close();

	await page.getByRole('button', { name: 'Edit younger' }).click();
	await page.getByRole('button', { name: 'Delete account' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Delete account' }).click();
	await expect(listed).toHaveCount(0);
	await rate(/Alice/, '');
	await rate(/Frankenstein/, '');
});

test('works on a phone and by keyboard', async ({ page }) => {
	await page.setViewportSize({ width: 375, height: 740 });
	await signIn(page, 'admin');
	for (const path of [
		'/',
		'/library',
		'/series',
		'/authors',
		'/lists',
		'/settings/libraries',
		'/settings/import',
		'/activity'
	]) {
		await page.goto(path);
		await expect(page.getByRole('main')).toBeVisible();
		const overflow = await page.evaluate(
			() => document.documentElement.scrollWidth - document.documentElement.clientWidth
		);
		expect(overflow, `${path} scrolls sideways`).toBeLessThanOrEqual(0);
		await accessible(page);
	}
	await page.goto('/');
	await page
		.getByRole('list', { name: 'Recently added' })
		.getByRole('link', { name: /Alice/ })
		.click();
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	await page.getByRole('button', { name: 'More controls' }).click();
	await expect(page.getByLabel('Speed')).toBeVisible();
	await accessible(page);

	await page.goto('/');
	await expect(page.getByRole('heading', { name: 'Recently added' })).toBeVisible();
	await expect(page.getByRole('button', { name: 'Sidebar' })).toBeHidden();
	await page.keyboard.press('Tab');
	await expect(page.getByRole('link', { name: 'Skip to content' })).toBeFocused();
});

test.describe('reading', () => {
	/** Anything a book gets the browser to ask for elsewhere. */
	const elsewhere: string[] = [];
	test.beforeEach(({ page }) => {
		page.on('request', (r) => {
			if (/tracker\.invalid/.test(r.url())) elsewhere.push(r.url());
		});
	});

	async function open(page: Page, title: string) {
		await signIn(page, 'admin');
		await page.goto('/library');
		await page.getByRole('link', { name: new RegExp(title) }).click();
		await page.getByRole('link', { name: /^(Read|Continue reading|Read again)$/ }).click();
	}

	test('adds the books to read', async ({ page }) => {
		await signIn(page, 'admin');
		await page.goto('/settings/libraries');
		await page.getByLabel('Name', { exact: true }).fill('Reading room');
		await page.getByLabel('Folder', { exact: true }).fill(join(media(), '..', 'reading'));
		await page.getByRole('button', { name: 'Add and scan' }).click();
		await expect(page.getByText('3 books added.')).toBeVisible({ timeout: 20_000 });
	});

	test('reads an EPUB without letting it run or call out', async ({ page }) => {
		await open(page, 'Hostile');
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		const holder = page.locator('iframe[title="Text of the book"]');
		const place = page.getByRole('slider', { name: 'Place in the book' });
		await expect(frame.getByRole('heading', { name: 'The First Part' })).toBeVisible();
		await expect(holder).toHaveAttribute('sandbox', 'allow-same-origin');
		await expect(frame.locator('script, iframe, object, video, form, input, svg')).toHaveCount(0);
		await expect(frame.locator('[onload], [onerror], a[href]')).toHaveCount(0);
		await expect(frame.locator('img[src*="tracker"]')).toHaveCount(0);
		await expect(frame.getByText('Styled from within.')).toHaveCSS('font-style', 'italic');
		await expect(frame.getByText('Styled from within.')).toHaveCSS('background-image', 'none');
		await expect(frame.getByText('First paragraph 1.')).toHaveCSS('text-indent', /px/);
		await frame.getByText('A script link').click();
		await expect(page).toHaveTitle('Hostile – Shelfphonic');
		await accessible(page);

		// Keys and buttons turn pages, and the place is saved.
		const pageOf = async () => (await holder.getAttribute('data-page'))!.split('/').map(Number);
		await expect(holder).toHaveAttribute('data-page', /\d+\/\d+/);
		await expect.poll(async () => (await pageOf())[1]!).toBeGreaterThan(3);
		const saved = page.waitForResponse(
			(r) => r.request().method() === 'PUT' && r.url().endsWith('/reading')
		);
		await page.keyboard.press('ArrowRight');
		await expect.poll(async () => (await pageOf())[0]).toBe(2);
		expect((await saved).status()).toBe(200);
		await page.getByRole('button', { name: 'Next page' }).click();
		await expect.poll(async () => (await pageOf())[0]).toBe(3);
		await page.keyboard.press('PageUp');
		await expect.poll(async () => (await pageOf())[0]).toBe(2);

		await page.getByRole('button', { name: 'Display settings' }).click();
		const before = (await pageOf())[1]!;
		for (let i = 0; i < 4; i++) await page.getByRole('button', { name: 'Larger text' }).click();
		await expect.poll(async () => (await pageOf())[1]!).toBeGreaterThan(before);
		await page.getByText('Sepia', { exact: true }).click();
		await expect(frame.locator('body')).toHaveCSS('background-color', 'rgb(243, 234, 214)');
		await accessible(page);
		await page.getByRole('button', { name: 'Close display settings' }).click();

		await page.getByRole('button', { name: 'Contents' }).click();
		await accessible(page);
		await page.getByRole('button', { name: 'The Second Part' }).click();
		await expect(frame.getByRole('heading', { name: 'The Second Part' })).toBeVisible();
		await expect(place).toHaveAttribute('aria-valuetext', /The Second Part/);
		await page.keyboard.press('ArrowLeft');
		await expect(frame.getByRole('heading', { name: 'The First Part' })).toBeAttached();
		await expect.poll(async () => (await pageOf())[0]! === (await pageOf())[1]!).toBe(true);

		// A link inside the book goes where it says.
		await page.keyboard.press('Home');
		await frame.getByRole('link', { name: 'Skip to the middle' }).click();
		const middle = frame.getByRole('heading', { name: 'The middle' });
		await expect(middle).toBeInViewport();

		// Coming back, on this device or another, starts at the same words.
		await page.keyboard.press('ArrowRight');
		await expect(middle).not.toBeInViewport();
		await page.waitForLoadState('networkidle');
		const words = await place.getAttribute('aria-valuetext');
		await page.reload();
		await expect(frame.getByRole('heading', { name: 'The middle' })).toBeAttached();
		await expect(place).toHaveAttribute('aria-valuetext', words!);

		await page.goto('/');
		await expect(page.getByRole('heading', { name: 'Continue reading' })).toBeVisible();
		await accessible(page);
		await page.getByRole('link', { name: 'Continue', exact: true }).click();
		await expect(place).toHaveAttribute('aria-valuetext', words!);
		expect(elsewhere).toEqual([]);
	});

	test('reads a comic, two pages at a time and right to left', async ({ page }) => {
		await open(page, 'Comic');
		const image = (n: number) => page.getByRole('img', { name: `Page ${n} of 5` });
		await expect(image(1)).toBeVisible();
		await expect.poll(() => image(1).evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(600);
		await accessible(page);
		await page.keyboard.press('ArrowRight');
		await expect(image(2)).toBeVisible();

		await page.getByRole('button', { name: 'Display settings' }).click();
		await page.getByLabel('Two pages side by side').check();
		await page.getByLabel('Read right to left').check();
		await accessible(page);
		await page.getByRole('button', { name: 'Close display settings' }).click();
		await expect(image(3)).toBeVisible();
		const left = async (n: number) => (await image(n).boundingBox())!.x;
		expect(await left(3)).toBeLessThan(await left(2));
		// Right to left, the left arrow goes on.
		await page.keyboard.press('ArrowLeft');
		await expect(image(4)).toBeVisible();
		await expect(image(5)).toBeVisible();
		await page.waitForLoadState('networkidle');
		await page.getByRole('link', { name: 'Back to the book' }).click();
		await expect(page.getByText('Finished', { exact: true })).toBeVisible();
		await page.getByRole('button', { name: 'Mark as unread' }).click();
		await expect(page.getByRole('link', { name: 'Read', exact: true })).toBeVisible();
	});

	test('reads a PDF', async ({ page }) => {
		await open(page, 'Paper');
		const canvas = page.locator('#content canvas');
		await expect(canvas).toHaveAttribute('data-page', '1');
		await expect(page.getByText('Words on the first page')).toBeAttached();
		await accessible(page);
		await page.getByRole('button', { name: 'Contents' }).click();
		await page.getByRole('button', { name: 'The second page' }).click();
		await expect(canvas).toHaveAttribute('data-page', '2');
		await expect(page.getByText('Words on the second page')).toBeAttached();
		// Scanned pages are often JBIG2 pictures, which need a decoder of their own.
		const shade = () =>
			canvas.evaluate((element: HTMLCanvasElement) => {
				const [x, y] = [(element.width * 300) / 612, element.height - (element.height * 300) / 792];
				return element.getContext('2d')!.getImageData(x, y, 1, 1).data[0];
			});
		await expect.poll(shade).toBe(0);
		// The decoder parses the file under a policy of its own.
		const decoder = page.workers().find((worker) => worker.url().includes('pdf.worker'))!;
		const script = await page.request.get(decoder.url());
		expect(script.headers()['content-security-policy']).toContain("default-src 'none'");
		await page.waitForLoadState('networkidle');
		await page.reload();
		// Both pages read, so the book is finished and opens at its beginning.
		await expect(canvas).toHaveAttribute('data-page', '1');
	});

	/** Nothing marked is left behind for the tests that follow. */
	async function unmarked(page: Page) {
		const marks = await page.evaluate(() =>
			location.pathname.split('/').filter(Boolean).slice(-1).join()
		);
		const headers = await signedIn(page.request);
		const path = `/api/v1/editions/${marks}/annotations`;
		const list = (await (await page.request.get(path, { headers })).json()) as { id: string }[];
		for (const { id } of list) await page.request.delete(`${path}/${id}`, { headers });
	}

	async function signedIn(request: APIRequestContext) {
		const answer = await request.post('/api/v1/auth/login', {
			data: { username: 'admin', password: PASSWORD, token_delivery: 'body' }
		});
		return { authorization: `Bearer ${(await answer.json()).access_token}` };
	}

	test('highlights words, keeps notes on them and finds them again', async ({ page }) => {
		await open(page, 'Hostile');
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		const mark = frame.locator('reader-mark');
		const holder = page.locator('iframe[title="Text of the book"]');
		await expect(holder).toHaveAttribute('data-page', /\d+\/\d+/);
		await unmarked(page);
		await page.reload();
		await expect(holder).toHaveAttribute('data-page', /\d+\/\d+/);
		await page.keyboard.press('Home');
		await expect(frame.getByRole('heading', { name: 'The First Part' })).toBeInViewport();

		// With a pointer: select, then pick a colour.
		await frame.getByText('Styled from within.').selectText();
		const selected = page.getByRole('group', { name: 'Selected text' });
		await expect(selected).toBeVisible();
		await accessible(page);
		await selected.getByRole('button', { name: 'Highlight green' }).click();
		await expect(mark).toHaveText('Styled from within.');
		await expect(mark).toHaveAttribute('data-colour', 'green');
		await expect(selected).toBeHidden();

		// Pressing the highlight opens it, where a note can be written.
		await mark.click();
		const list = page.getByRole('list', { name: 'Notes and highlights' });
		const item = list.getByRole('listitem').filter({ hasText: 'Styled from within.' });
		await item.getByRole('button', { name: 'Add note' }).click();
		await item.getByRole('textbox', { name: 'Note' }).fill('Worth <b>keeping</b>');
		await item.getByRole('button', { name: 'Save note' }).click();
		await expect(item.getByText('Worth <b>keeping</b>')).toBeVisible();
		await item.getByRole('combobox', { name: 'Highlight colour' }).selectOption('pink');
		await expect(mark).toHaveAttribute('data-colour', 'pink');
		await accessible(page);

		const exported = page.getByRole('link', { name: 'Markdown' });
		const file = await page.request.get((await exported.getAttribute('href'))!);
		expect(await file.text()).toContain('Worth <b>keeping</b>');

		// By keyboard alone: choose a sentence from the page.
		await page.getByRole('button', { name: 'Highlight a sentence' }).press('Enter');
		await page
			.getByRole('list', { name: 'Sentences on this page' })
			.getByRole('button')
			.first()
			.press('Enter');
		await expect(selected.getByRole('button', { name: 'Highlight yellow' })).toBeFocused();
		await page.keyboard.press('Enter');
		await expect(frame.locator('reader-mark[data-colour="yellow"]').first()).toBeAttached();

		// Kept on the server, and drawn again at another size.
		await page.reload();
		await expect(frame.locator('reader-mark[data-colour="pink"]')).toHaveText(
			'Styled from within.'
		);
		await page.getByRole('button', { name: 'Contents' }).click();
		await page.getByRole('button', { name: 'The Second Part' }).click();
		await expect(frame.getByRole('heading', { name: 'The Second Part' })).toBeVisible();
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		await item.getByRole('button', { name: 'Go to' }).click();
		await expect(frame.getByText('Styled from within.')).toBeInViewport();

		// The list of every book leads back to the words.
		const address = new URL(page.url()).pathname;
		await page.goto('/notes?q=keeping');
		await page.getByRole('link', { name: 'Go to' }).click();
		await expect(frame.getByText('Styled from within.')).toBeInViewport();
		// `unmarked` reads the edition from the end of the address.
		await page.goto(address);
		await expect(holder).toHaveAttribute('data-page', /\d+\/\d+/);

		// Words that are not in the book are said to be missing, not guessed at.
		const headers = await signedIn(page.request);
		const edition = page.url().split('/').at(-1)!;
		await page.request.post(`/api/v1/editions/${edition}/annotations`, {
			headers,
			data: {
				kind: 'highlight',
				colour: 'blue',
				anchor: {
					chapter: 0,
					chapter_path: 'one.xhtml',
					start: 5,
					end: 40,
					quote: 'These words were taken out of it.'
				}
			}
		});
		await page.reload();
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		const gone = list.getByRole('listitem').filter({ hasText: 'taken out of it' });
		await gone.getByRole('button', { name: 'Go to' }).click();
		await expect(gone.getByText("can't be found")).toBeVisible();

		// A bookmark, on a narrow phone.
		await page.setViewportSize({ width: 320, height: 640 });
		await page.getByRole('button', { name: 'Bookmark this page' }).click();
		await expect(page.getByText('This page is bookmarked.')).toBeVisible();
		await accessible(page);
		// The bookmark quotes the top of the page, which holds the same words.
		const noted = item.filter({ hasText: 'keeping' });
		await noted.getByRole('button', { name: 'Remove' }).click();
		await page.getByRole('button', { name: 'Remove', exact: true }).last().click();
		await expect(noted).toHaveCount(0);
		await expect(frame.locator('reader-mark[data-colour="pink"]')).toHaveCount(0);
		await page.getByRole('button', { name: 'Close notes and highlights' }).click();
		await frame.getByText('First paragraph 1.').first().selectText();
		await expect(selected).toBeVisible();
		await accessible(page);
		const overflow = await page.evaluate(
			() => document.documentElement.scrollWidth - document.documentElement.clientWidth
		);
		expect(overflow).toBeLessThanOrEqual(0);
		await selected.getByRole('button', { name: 'Dismiss' }).click();
		await unmarked(page);
		await page.setViewportSize({ width: 1280, height: 720 });
		expect(elsewhere).toEqual([]);
	});

	test('bookmarks pages of a PDF and a comic, with notes', async ({ page }) => {
		await signIn(page, 'admin');
		for (const [title, listed] of [
			['Paper', 'Notes and highlights'],
			['Comic', 'Bookmarks']
		] as const) {
			const closing = `Close ${listed.toLowerCase()}`;
			await page.goto('/library');
			await page.getByRole('link', { name: new RegExp(title) }).click();
			await page.getByRole('link', { name: /^(Read|Continue reading|Read again)$/ }).click();
			const where = page.getByRole('slider', { name: 'Place in the book' });
			await expect(where).toHaveAttribute('aria-valuetext', /Page/);
			await unmarked(page);
			await page.keyboard.press('Home');
			await page.keyboard.press('ArrowRight');
			await expect(where).toHaveValue('2');
			await page.getByRole('button', { name: listed }).click();
			await page.getByRole('button', { name: 'Bookmark this page' }).click();
			const item = page.getByRole('list', { name: listed }).getByRole('listitem');
			await expect(item).toContainText('Page 2');
			await item.getByRole('button', { name: 'Add note' }).click();
			await item.getByRole('textbox', { name: 'Note' }).fill('Look again');
			await item.getByRole('button', { name: 'Save note' }).click();
			await expect(item).toContainText('Look again');
			await accessible(page);
			await page.getByRole('button', { name: closing }).click();
			await page.keyboard.press('Home');
			await expect(where).toHaveValue('1');
			await page.getByRole('button', { name: listed }).click();
			await item.getByRole('button', { name: 'Go to' }).click();
			await expect(where).toHaveValue('2');
			await unmarked(page);
		}
	});

	test('highlights words in a PDF, and lists them with every other book', async ({ page }) => {
		await open(page, 'Paper');
		const where = page.getByRole('slider', { name: 'Place in the book' });
		await expect(where).toHaveAttribute('aria-valuetext', /Page/);
		await unmarked(page);
		await page.reload();
		await expect(where).toHaveAttribute('aria-valuetext', /Page/);
		await page.keyboard.press('Home');
		const canvas = page.locator('#content canvas');
		await expect(canvas).toHaveAttribute('data-page', '1');
		const mark = page.locator('#content reader-mark');

		// With a pointer.
		await page.getByText('Words on the first page').selectText();
		const selected = page.getByRole('group', { name: 'Selected text' });
		await selected.getByRole('button', { name: 'Highlight green' }).click();
		await expect(mark).toHaveText('Words on the first page');
		await expect(mark).toHaveAttribute('data-colour', 'green');
		await expect(selected).toBeHidden();
		await mark.click();
		const list = page.getByRole('list', { name: 'Notes and highlights' });
		const item = list.getByRole('listitem').filter({ hasText: 'first page' });
		await expect(item).toContainText('Highlight · Page 1');
		await item.getByRole('button', { name: 'Add note' }).click();
		await item.getByRole('textbox', { name: 'Note' }).fill('Opening words');
		await item.getByRole('button', { name: 'Save note' }).click();
		await expect(item.getByText('Opening words')).toBeVisible();
		await item.getByRole('combobox', { name: 'Highlight colour' }).selectOption('pink');
		await expect(mark).toHaveAttribute('data-colour', 'pink');
		await accessible(page);
		await page.getByRole('button', { name: 'Close notes and highlights' }).click();

		// By keyboard, on the second page.
		await page.keyboard.press('ArrowRight');
		await expect(canvas).toHaveAttribute('data-page', '2');
		await expect(mark).toHaveCount(0);
		await page.getByRole('button', { name: 'Notes and highlights' }).press('Enter');
		await page.getByRole('button', { name: 'Highlight a sentence' }).press('Enter');
		await page
			.getByRole('list', { name: 'Sentences on this page' })
			.getByRole('button', { name: 'Words on the second page' })
			.press('Enter');
		await expect(selected.getByRole('button', { name: 'Highlight yellow' })).toBeFocused();
		await page.keyboard.press('Enter');
		await expect(mark).toHaveText('Words on the second page');

		// Kept on the server, drawn again, and gone to from another page. The last page was
		// reached, so the book opens at its beginning.
		await page.reload();
		await expect(canvas).toHaveAttribute('data-page', '1');
		await expect(mark).toHaveText('Words on the first page');
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		await list
			.getByRole('listitem')
			.filter({ hasText: 'second page' })
			.getByRole('button', { name: 'Go to' })
			.click();
		await expect(canvas).toHaveAttribute('data-page', '2');
		await expect(mark).toHaveAttribute('data-colour', 'yellow');
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		await item.getByRole('button', { name: 'Go to' }).click();
		await expect(canvas).toHaveAttribute('data-page', '1');
		await expect(mark).toHaveText('Words on the first page');

		// The list of everything, searched and filtered.
		await page.goto('/notes');
		const found = page.getByRole('list', { name: 'Notes and highlights' }).getByRole('listitem');
		await expect(found).toHaveCount(2);
		await expect(found.first()).toContainText('Paper');
		await accessible(page);
		await page
			.getByRole('searchbox', { name: 'Words in a passage, note or title' })
			.fill('OPENING');
		await page.getByRole('button', { name: 'Search', exact: true }).click();
		await expect(page).toHaveURL(/q=OPENING/);
		await expect(found).toHaveCount(1);
		await page.getByRole('combobox', { name: 'Colour' }).selectOption('yellow');
		await expect(page.getByText('Nothing matches.')).toBeVisible();
		await page.getByRole('combobox', { name: 'Colour' }).selectOption('');
		await expect(found).toHaveCount(1);
		await page.getByRole('combobox', { name: 'Show' }).selectOption('notes');
		await expect(found).toHaveCount(1);
		await page.setViewportSize({ width: 320, height: 640 });
		await accessible(page);
		expect(await sideways(page)).toBeLessThanOrEqual(0);

		// From the list to the place itself.
		await found.getByRole('link', { name: 'Go to' }).click();
		await expect(canvas).toHaveAttribute('data-page', '1');
		await expect(mark).toHaveText('Words on the first page');
		await unmarked(page);
	});

	test('counts only time spent reading towards a daily goal', async ({ page }) => {
		await page.clock.install();
		await open(page, 'Hostile');
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		await expect(frame.getByRole('heading', { level: 1 })).toBeVisible();
		// Two pages a minute apart are two minutes of reading; ten minutes away are none.
		await page.keyboard.press('ArrowRight');
		for (let minute = 0; minute < 2; minute++) {
			await page.clock.fastForward('01:00');
			await page.keyboard.press('ArrowRight');
		}
		await page.clock.fastForward('10:00');
		const sent = page.waitForResponse(
			(r) => r.request().method() === 'PUT' && r.url().includes('/reading-time/')
		);
		await page.keyboard.press('ArrowLeft');
		expect((await sent).status()).toBe(204);
		await page.getByRole('link', { name: 'Back to the book' }).click();

		await page.goto('/statistics');
		const goals = page.getByRole('region', { name: 'Goals' });
		await goals.getByRole('button', { name: 'Set a goal' }).click();
		await goals.getByLabel('Minutes of reading a day').fill('1');
		await goals.getByRole('button', { name: 'Save goals' }).click();
		// What the other tests read here is a few seconds; the idle ten minutes are not in it.
		await expect(goals.getByText(/^[23] of 1 minute$/)).toBeVisible();
		await expect(goals.getByText(/Streak: 1 day, longest 1 day\./)).toBeVisible();
		await accessible(page);
		await goals.getByRole('button', { name: 'Change goals' }).click();
		await goals.getByLabel('Minutes of reading a day').fill('');
		await goals.getByRole('button', { name: 'Save goals' }).click();
		await expect(goals.getByRole('button', { name: 'Set a goal' })).toBeVisible();
	});

	test('sets the type, with a font of your own', async ({ page }) => {
		await open(page, 'Hostile');
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		const body = frame.locator('body');
		await expect(frame.getByRole('heading', { level: 1 })).toBeVisible();
		const width = () => frame.locator('reader-view').evaluate((v) => v.clientWidth);
		const medium = await width();
		await page.getByRole('button', { name: 'Display settings' }).click();
		await page.getByLabel('Line spacing').selectOption('Loose');
		await expect
			.poll(() =>
				body.evaluate((b) => {
					const style = getComputedStyle(b);
					return Math.round((parseFloat(style.lineHeight) / parseFloat(style.fontSize)) * 10);
				})
			)
			.toBe(21);
		await page.getByLabel('Margins').selectOption('Wide');
		await expect.poll(width).toBeLessThan(medium);
		const font = page.getByLabel('Font', { exact: true });
		await font.selectOption('Monospace');
		await expect(body).toHaveCSS('font-family', /monospace/);

		// Only a font is taken.
		const add = page.getByLabel(/^Add a font/);
		await add.setInputFiles({
			name: 'not.ttf',
			mimeType: 'font/ttf',
			buffer: Buffer.from('<script>alert(1)</script>')
		});
		await expect(page.getByText("That file isn't a font")).toBeVisible();
		await add.setInputFiles(
			join(
				import.meta.dirname,
				'../node_modules/pdfjs-dist/standard_fonts/LiberationSans-Regular.ttf'
			)
		);
		await expect(body).toHaveCSS('font-family', /^"?own-/);
		// Loaded from its bytes, under the same content security policy as before.
		const loaded = () =>
			body.evaluate((b) =>
				Array.from(b.ownerDocument.fonts, (face) => `${face.family} ${face.status}`)
			);
		await expect.poll(loaded).toEqual([expect.stringMatching(/own-.* loaded/)]);
		await expect(font.locator('option:checked')).toHaveText('LiberationSans-Regular');
		await accessible(page);
		await page.setViewportSize({ width: 320, height: 640 });
		expect(await sideways(page)).toBeLessThanOrEqual(0);
		await accessible(page);

		// It is still there, and still chosen, after a reload.
		await page.reload();
		await expect(body).toHaveCSS('font-family', /^"?own-/);
		await expect.poll(loaded).toEqual([expect.stringMatching(/own-.* loaded/)]);
		await page.getByRole('button', { name: 'Display settings' }).click();
		await page.getByRole('button', { name: 'Remove the font LiberationSans-Regular' }).click();
		await expect(page.getByRole('list', { name: 'Your fonts' })).toHaveCount(0);
		await expect(body).toHaveCSS('font-family', /Georgia/);

		// A real WOFF2, which the server unpacks to check and the browser draws with.
		await add.setInputFiles(
			join(
				import.meta.dirname,
				'../node_modules/@fontsource-variable/literata/files/literata-latin-wght-normal.woff2'
			)
		);
		await expect(body).toHaveCSS('font-family', /^"?own-/);
		await expect.poll(loaded).toContainEqual(expect.stringMatching(/own-.* loaded/));
		await page.getByRole('button', { name: 'Remove the font literata-latin-wght-normal' }).click();
		await expect(page.getByRole('list', { name: 'Your fonts' })).toHaveCount(0);
		expect(elsewhere).toEqual([]);
	});

	test('scrolls a book from chapter to chapter and keeps the place', async ({ page }) => {
		await open(page, 'Hostile');
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		const holder = page.locator('iframe[title="Text of the book"]');
		const place = page.getByRole('slider', { name: 'Place in the book' });
		await expect(holder).toHaveAttribute('data-page', /\d+\/\d+/);
		await unmarked(page);
		await page.reload();
		await expect(holder).toHaveAttribute('data-page', /\d+\/\d+/);
		await page.getByRole('button', { name: 'Display settings' }).click();
		await page.getByText('Scrolling', { exact: true }).click();
		await accessible(page);
		await page.getByRole('button', { name: 'Close display settings' }).click();
		const view = frame.getByRole('region', { name: 'Text of the book' });
		const first = frame.getByRole('heading', { name: 'The First Part' });
		const second = frame.getByRole('heading', { name: 'The Second Part' });
		await page.keyboard.press('Home');
		await expect(first).toBeInViewport();
		// The next chapter is already there to scroll into.
		await expect(second).toBeAttached();
		await expect(frame.locator('script, iframe, object, video, form, input, svg')).toHaveCount(0);

		const scrolled = () => view.evaluate((v) => v.scrollTop);
		const top = await scrolled();
		let saved = page.waitForResponse(
			(r) => r.request().method() === 'PUT' && r.url().endsWith('/reading')
		);
		await page.keyboard.press('ArrowDown');
		await expect.poll(scrolled).toBeGreaterThan(top);
		await page.keyboard.press('PageDown');
		await expect.poll(scrolled).toBeGreaterThan(top + 300);
		await expect(first).not.toBeInViewport();
		expect((await saved).status()).toBe(200);
		// A tap at the side doesn't jump.
		const before = await scrolled();
		await frame.locator('body').click({ position: { x: 4, y: 200 } });
		expect(await scrolled()).toBe(before);

		// On into the second chapter, by scrolling alone.
		saved = page.waitForResponse(
			async (r) =>
				r.request().method() === 'PUT' &&
				r.url().endsWith('/reading') &&
				((await r.json()) as { location: string }).location.startsWith('1:')
		);
		await second.evaluate((h) => h.scrollIntoView());
		await expect(place).toHaveAttribute('aria-valuetext', /The Second Part/);
		await saved;
		await page.keyboard.press('PageDown');
		await page.keyboard.press('PageDown');
		await page.waitForTimeout(800);
		await page.waitForLoadState('networkidle');
		const percent = async () => Number(await place.inputValue()) / 10;
		const reached = await percent();
		const visible = () =>
			view.evaluate((v) => {
				const top = v.getBoundingClientRect().top;
				const found = Array.from(v.querySelectorAll('p')).find(
					(p) => p.getBoundingClientRect().bottom > top + 1
				);
				return found?.textContent?.slice(0, 30);
			});
		const reading = await visible();
		await page.reload();
		// The same words are at the top, to the line.
		await expect.poll(visible).toBe(reading);
		await expect(place).toHaveAttribute('aria-valuetext', /The Second Part/);
		expect(Math.abs((await percent()) - reached)).toBeLessThan(1.5);

		// Scrolling back up brings the chapter before.
		for (let i = 0; i < 40 && !(await first.isVisible()); i++) {
			await page.keyboard.press('PageUp');
			await page.waitForTimeout(50);
		}
		await expect(first).toBeAttached();

		// The contents, and highlights.
		await page.getByRole('button', { name: 'Contents' }).click();
		await page.getByRole('button', { name: 'The Second Part' }).click();
		await expect(second).toBeInViewport();
		await page.getByRole('button', { name: 'Contents' }).click();
		await page.getByRole('button', { name: 'The First Part' }).click();
		await expect(first).toBeInViewport();
		await frame.getByText('Styled from within.').selectText();
		const selected = page.getByRole('group', { name: 'Selected text' });
		await selected.getByRole('button', { name: 'Highlight blue' }).click();
		const mark = frame.locator('reader-mark');
		await expect(mark).toHaveText('Styled from within.');
		await page.keyboard.press('End');
		await expect(place).toHaveValue('1000');
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		await page.getByRole('button', { name: 'Go to' }).click();
		await expect(mark).toBeInViewport();
		await page.getByRole('button', { name: 'Highlight a sentence' }).count();
		await page.getByRole('button', { name: 'Notes and highlights' }).press('Enter');
		await page.getByRole('button', { name: 'Highlight a sentence' }).press('Enter');
		await expect(
			page.getByRole('list', { name: 'Sentences on this page' }).getByRole('button').first()
		).toBeVisible();
		await page.getByRole('button', { name: 'Close notes and highlights' }).click();

		// On a narrow phone.
		await page.setViewportSize({ width: 320, height: 640 });
		expect(await sideways(page)).toBeLessThanOrEqual(0);
		await expect(mark).toBeInViewport();
		await accessible(page);

		// And back to pages, at the same words.
		await page.getByRole('button', { name: 'Display settings' }).click();
		await page.getByText('Pages', { exact: true }).click();
		await page.getByRole('button', { name: 'Close display settings' }).click();
		await expect(mark).toBeInViewport();
		await expect(frame.locator('reader-page')).toHaveCount(1);
		await unmarked(page);
		const headers = await signedIn(page.request);
		const edition = page.url().split('/').at(-1)!;
		await page.request.delete(`/api/v1/editions/${edition}/reading`, { headers });
		expect(elsewhere).toEqual([]);
	});

	test('scrolls a long book both ways without losing its place', async ({ browser, baseURL }) => {
		// Eight chapters, answered here. A service worker would take the requests out of reach.
		const context = await browser.newContext({ baseURL, serviceWorkers: 'block' });
		const page = await context.newPage();
		await page.route(/\/api\/v1\/editions\/[^/]+\/book$/, (route) =>
			route.fulfill({
				json: {
					format: 'epub',
					chapters: Array.from({ length: 8 }, (_, i) => ({ path: `${i}.xhtml`, size: 100 })),
					contents: [],
					pages: 0,
					right_to_left: false
				}
			})
		);
		await page.route(/\/book\/resource\?/, (route) => {
			const chapter = Number.parseInt(new URL(route.request().url()).searchParams.get('path')!);
			const words = Array.from(
				{ length: 20 },
				(_, i) => `<p>${chapter * 100 + i}. ${'The quiet river ran on. '.repeat(8)}</p>`
			);
			return route.fulfill({
				contentType: 'text/plain',
				body: `<html xmlns="http://www.w3.org/1999/xhtml"><body>${words.join('')}</body></html>`
			});
		});
		// Nothing is saved: the places are of a book that isn't there.
		await page.route(/\/reading$/, (route) =>
			route.request().method() === 'PUT' ? route.abort() : route.fulfill({ json: null })
		);
		await page.addInitScript(() => localStorage.setItem('reader', '{"flow":"scroll"}'));
		await open(page, 'Hostile');
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		const view = frame.getByRole('region', { name: 'Text of the book' });
		await expect(frame.getByText(/^0\. /)).toBeInViewport();
		/** The number of the paragraph at the top of the screen. */
		const top = () =>
			view.evaluate((v) => {
				const edge = v.getBoundingClientRect().top;
				const found = Array.from(v.querySelectorAll('p')).find(
					(p) => p.getBoundingClientRect().bottom > edge + 1
				);
				return Number.parseInt(found?.textContent ?? '-1');
			});
		// Paragraphs counted through the whole book.
		const at = async () => {
			const n = await top();
			return Math.floor(n / 100) * 20 + (n % 100);
		};
		const held = () =>
			view.evaluate((v) =>
				Array.from(v.querySelectorAll('reader-page'), (p) =>
					Number((p as HTMLElement).dataset.chapter)
				)
			);
		async function scrollTo(end: number, key: 'PageDown' | 'PageUp') {
			const forward = key === 'PageDown';
			let last = await at();
			for (let i = 0; i < 150 && (forward ? last < end : last > end); i++) {
				await page.keyboard.press(key);
				await page.waitForTimeout(100);
				const now = await at();
				// Never backwards, and never more than a screen and a bit at once.
				const moved = forward ? now - last : last - now;
				expect(moved).toBeGreaterThanOrEqual(0);
				expect(moved).toBeLessThanOrEqual(12);
				last = now;
				const chapters = await held();
				expect(chapters.length).toBeLessThanOrEqual(5);
				expect(chapters).toEqual(chapters.map((_, n) => chapters[0]! + n));
			}
		}
		await scrollTo(140, 'PageDown');
		expect(await at()).toBeGreaterThanOrEqual(140);
		expect(await held()).not.toContain(0);
		await scrollTo(0, 'PageUp');
		expect(await at()).toBe(0);
		expect(await held()).not.toContain(7);
		await context.close();
	});

	test('turns pages by swiping on a phone', async ({ browser }) => {
		const context = await browser.newContext({
			hasTouch: true,
			isMobile: true,
			viewport: { width: 375, height: 740 }
		});
		const page = await context.newPage();
		await open(page, 'Hostile');
		const holder = page.locator('iframe[title="Text of the book"]');
		await expect(holder).toHaveAttribute('data-page', /^\d+\/\d+$/);
		const current = async () => Number((await holder.getAttribute('data-page'))!.split('/')[0]);
		const start = await current();
		const touch = await context.newCDPSession(page);
		const swipe = async (from: number, to: number) => {
			const point = (x: number) => ({ touchPoints: [{ x, y: 400 }] });
			await touch.send('Input.dispatchTouchEvent', { type: 'touchStart', ...point(from) });
			await touch.send('Input.dispatchTouchEvent', { type: 'touchMove', ...point(to) });
			await touch.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
		};
		await swipe(300, 60);
		await expect.poll(current).toBe(start + 1);
		await swipe(60, 300);
		await expect.poll(current).toBe(start);
		await page.touchscreen.tap(340, 400);
		await expect.poll(current).toBe(start + 1);
		const overflow = await page.evaluate(
			() => document.documentElement.scrollWidth - document.documentElement.clientWidth
		);
		expect(overflow).toBeLessThanOrEqual(0);
		await accessible(page);
		await context.close();
	});
});

test('opens without a connection and keeps nothing private', async ({ page, context }) => {
	await signIn(page, 'admin');
	await page.evaluate(() => navigator.serviceWorker.ready);
	const kept = () =>
		page.evaluate(async () => {
			const urls: string[] = [];
			for (const name of await caches.keys()) {
				for (const request of await (await caches.open(name)).keys()) urls.push(request.url);
			}
			return urls.map((url) => new URL(url).pathname);
		});
	await page
		.getByRole('navigation', { name: 'Main' })
		.getByRole('link', { name: 'Library' })
		.click();
	await expect(page.getByRole('link', { name: /Alice/ }).first()).toBeVisible();

	await context.setOffline(true);
	await page.reload();
	await expect(page.getByRole('heading', { name: "Can't reach your server" })).toBeVisible();
	await accessible(page);

	// The connection returning is noticed, and the person is still signed in.
	await context.setOffline(false);
	await expect(page.getByRole('link', { name: /Alice/ }).first()).toBeVisible();
	const urls = await kept();
	expect(urls).toContain('/');
	expect(urls.some((url) => url.startsWith('/_app/immutable/'))).toBe(true);
	expect(urls.filter((url) => url.startsWith('/api/'))).toEqual([]);
});

test('gives a reading app its own password, and takes it away again', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/settings/apps');
	await expect(page.getByText('None yet.')).toBeVisible();
	await expect(page.getByText(/doesn't use HTTPS/)).toBeVisible();
	await accessible(page);

	await page.getByLabel('Name').fill('Bedside reader');
	await page.getByLabel('Your account password').fill('not the password');
	await page.getByRole('button', { name: 'Create' }).click();
	await expect(page.getByRole('alert')).toContainText("isn't right");
	await page.getByLabel('Your account password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Create' }).click();
	const heading = page.getByRole('heading', { name: 'Password for Bedside reader' });
	await expect(heading).toBeFocused();
	const password = (await heading.locator('~ p').first().innerText()).trim();
	expect(password).toMatch(/^[a-z2-9]{4}(-[a-z2-9]{4}){3}$/);
	await accessible(page);
	await page.setViewportSize({ width: 375, height: 740 });
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	await accessible(page);

	// What a reading app does: a request with no password, then one with it.
	const basic = `Basic ${Buffer.from(`admin:${password}`).toString('base64')}`;
	const open = () => page.request.get('/opds/books', { headers: { authorization: basic } });
	expect((await page.request.get('/opds')).status()).toBe(401);
	const feed = await open();
	expect(feed.status()).toBe(200);
	expect(await feed.text()).toContain('<title>Emma</title>');

	await page.getByRole('button', { name: 'Revoke Bedside reader' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Revoke' }).click();
	await expect(page.getByText('None yet.')).toBeVisible();
	await expect(heading).toBeHidden();
	expect((await open()).status()).toBe(401);
});

test('makes an API key that is shown once, only reads, and can be revoked', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/settings/api-keys');
	await expect(page.getByText('None yet.')).toBeVisible();
	await accessible(page);

	await page.getByLabel('Name').fill('Nightly script');
	await page.getByLabel('Current password').fill('not the password');
	await page.getByRole('button', { name: 'Create key' }).click();
	await expect(page.getByRole('alert')).toContainText("isn't right");
	await page.getByLabel('Current password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Create key' }).click();
	const heading = page.getByRole('heading', { name: 'Key for Nightly script' });
	await expect(heading).toBeFocused();
	const key = (await heading.locator('~ p').first().innerText()).trim();
	expect(key).toMatch(/^shp_[0-9a-f]{64}$/);
	await page.setViewportSize({ width: 320, height: 700 });
	expect(await sideways(page)).toBeLessThanOrEqual(0);
	await accessible(page);

	// What a script does, with the cookie of this browser left out of it.
	const script = await requests.newContext({
		baseURL: new URL(page.url()).origin,
		extraHTTPHeaders: { authorization: `Bearer ${key}` }
	});
	expect((await script.get('/api/v1/works')).status()).toBe(200);
	expect((await script.get('/api/v1/users')).status()).toBe(403);
	const asked = { title: 'Emma', author: 'Jane Austen', kind: 'ebook' };
	expect((await script.post('/api/v1/requests', { data: asked })).status()).toBe(403);

	await page.reload();
	await expect(page.getByText(key)).toHaveCount(0);
	await expect(page.getByRole('list', { name: 'API keys' })).toContainText('Last used');
	await page.getByRole('button', { name: 'Revoke Nightly script' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Revoke' }).click();
	await expect(page.getByText('None yet.')).toBeVisible();
	expect((await script.get('/api/v1/works')).status()).toBe(401);
	await script.dispose();
});

test('shows an administrator what the server is doing, as it happens', async ({ page }) => {
	await signIn(page, 'admin');
	await page.getByRole('link', { name: 'Activity' }).click();
	await page.getByRole('link', { name: 'Server' }).click();
	const playing = page.getByRole('region', { name: 'Playing now' });
	await expect(playing).toBeVisible();
	await expect(page.getByRole('region', { name: 'Storage' })).toContainText('Reachable');
	await expect(page.getByRole('region', { name: 'Machine' })).toContainText('Uptime');

	// Something starts to play while the page is open, and appears without being reloaded.
	const found = await (await page.request.get('/api/v1/works?q=Alice')).json();
	const work = await (await page.request.get(`/api/v1/works/${found.items[0].id}`)).json();
	const file = work.editions[0].files[0].id;
	expect((await page.request.get(`/api/v1/files/${file}/stream`)).status()).toBe(200);
	// Earlier tests may have left players of their own listed.
	const mine = playing
		.getByRole('listitem')
		.filter({ has: page.getByRole('heading', { name: 'admin' }) })
		.filter({ hasText: 'Local folder, Classics' })
		.first();
	await expect(mine).toBeVisible({ timeout: 10_000 });
	await expect(mine).toContainText('MP3');
	await expect(mine).toContainText('Direct');
	await accessible(page);

	// A stream that fails is listed by its pattern, not by which book it was.
	expect((await page.request.get('/api/v1/files/not-a-file/stream')).status()).toBe(404);
	const errors = page.getByRole('region', { name: 'Stream errors' });
	await expect(errors).toContainText('/api/v1/files/{id}/stream', { timeout: 10_000 });
	await expect(errors).not.toContainText('not-a-file');

	await page.setViewportSize({ width: 320, height: 700 });
	expect(await sideways(page)).toBeLessThanOrEqual(0);
	await accessible(page);
});

test('sends a signed test to a webhook and shows how it went', async ({ page }) => {
	const received: { signature: string; timestamp: string; body: string }[] = [];
	let answer = 204;
	const receiver = createServer((request, response) => {
		let body = '';
		request.on('data', (chunk) => (body += chunk));
		request.on('end', () => {
			received.push({
				signature: String(request.headers['x-shelfphonic-signature']),
				timestamp: String(request.headers['x-shelfphonic-timestamp']),
				body
			});
			response.writeHead(answer).end();
		});
	});
	await new Promise<void>((ready) => receiver.listen(0, '127.0.0.1', ready));
	const { port } = receiver.address() as { port: number };

	try {
		await signIn(page, 'admin');
		await page.goto('/settings/webhooks');
		await expect(page.getByText('Nothing is sent anywhere.')).toBeVisible();
		await accessible(page);

		await page.getByLabel('Name').fill('Home automation');
		await page.getByLabel('Address').fill(`http://127.0.0.1:${port}/hook/private-token`);
		await page.getByRole('button', { name: 'Add webhook' }).click();
		await expect(page.getByRole('alert')).toContainText('at least one');
		await page.getByLabel('Someone asked for a book').check();
		await page.getByRole('button', { name: 'Add webhook' }).click();

		const heading = page.getByRole('heading', { name: 'Signing secret for Home automation' });
		await expect(heading).toBeFocused();
		const secret = (await heading.locator('~ p').first().innerText()).trim();
		await expect(page.getByText('private-token')).toHaveCount(0);

		await page.getByRole('button', { name: 'Send test to Home automation' }).click();
		await expect(page.getByRole('list', { name: 'Webhooks' })).toContainText(
			'delivered (status 204)'
		);
		const sent = received[0]!;
		const digest = createHmac('sha256', secret).update(`${sent.timestamp}.${sent.body}`);
		expect(sent.signature).toBe(`sha256=${digest.digest('hex')}`);

		answer = 500;
		await page.getByRole('button', { name: 'Send test to Home automation' }).click();
		await expect(page.getByRole('alert')).toContainText('status 500');
		await page.setViewportSize({ width: 320, height: 700 });
		expect(await sideways(page)).toBeLessThanOrEqual(0);
		await accessible(page);

		await page.getByRole('button', { name: 'Edit Home automation' }).click();
		expect(await sideways(page)).toBeLessThanOrEqual(0);
		await page.getByRole('button', { name: 'Cancel' }).click();
		await page.getByRole('button', { name: 'Turn off Home automation' }).click();
		await expect(page.getByRole('heading', { name: 'Home automation (off)' })).toBeVisible();
		await page.getByRole('button', { name: 'Remove Home automation' }).click();
		await page.getByRole('dialog').getByRole('button', { name: 'Remove' }).click();
		await expect(page.getByText('Nothing is sent anywhere.')).toBeVisible();
	} finally {
		receiver.close();
	}
});

/** What an authenticator app would show, `offset` steps of 30 seconds from now. */
function authenticator(key: string, offset = 0) {
	let bits = '';
	for (const letter of key.replaceAll(' ', '')) {
		bits += 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'.indexOf(letter).toString(2).padStart(5, '0');
	}
	const secret = Buffer.from((bits.match(/.{8}/g) ?? []).map((byte) => parseInt(byte, 2)));
	const step = Buffer.alloc(8);
	step.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000) + offset));
	const digest = createHmac('sha1', secret).update(step).digest();
	const at = digest[digest.length - 1]! & 15;
	return String((digest.readUInt32BE(at) & 0x7fffffff) % 1_000_000).padStart(6, '0');
}

test('lets KOReader keep a place, once a password is made for it', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/settings/apps');
	await page.getByLabel('KOReader progress sync').check();
	await page.getByLabel('Name').fill('Pocket reader');
	await page.getByLabel('Your account password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Create' }).click();
	const heading = page.getByRole('heading', { name: 'Password for Pocket reader' });
	await expect(heading).toBeFocused();
	const password = (await heading.locator('~ p').first().innerText()).trim();
	expect(password).toMatch(/^[a-z2-9]{16}$/);
	await accessible(page);
	await page.setViewportSize({ width: 375, height: 740 });
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	await page.emulateMedia({ colorScheme: 'dark' });
	await accessible(page);

	// What KOReader sends: the username and the MD5 of what was typed.
	const headers = {
		'x-auth-user': 'admin',
		'x-auth-key': createHash('md5').update(password).digest('hex')
	};
	const check = () => page.request.get('/kosync/users/auth', { headers });
	expect((await check()).status()).toBe(200);
	const pushed = await page.request.put('/kosync/syncs/progress', {
		headers,
		data: { document: 'abc123', progress: '7', percentage: 0.5, device: 'e2e', device_id: 'e2e' }
	});
	expect(pushed.status()).toBe(200);
	const pulled = await page.request.get('/kosync/syncs/progress/abc123', { headers });
	expect(await pulled.json()).toMatchObject({ progress: '7', percentage: 0.5 });

	await page.getByRole('button', { name: 'Revoke Pocket reader' }).click();
	await expect(page.getByText('The device using it stops syncing.')).toBeVisible();
	await page.getByRole('dialog').getByRole('button', { name: 'Revoke' }).click();
	await expect(page.getByText('Pocket reader can no longer sign in.')).toBeVisible();
	expect((await check()).status()).toBe(401);
});

test('asks for a second step once it is set up, and lets an administrator reset it', async ({
	page
}) => {
	await signIn(page, 'admin');
	await page.goto('/settings/people');
	await page.getByRole('button', { name: 'Add a person' }).click();
	await page.getByLabel('Username').fill('careful');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Create account' }).click();
	await expect(page.getByRole('heading', { name: 'careful' })).toBeVisible();
	await page.context().clearCookies();

	await signIn(page, 'careful');
	await page.goto('/settings');
	await accessible(page);
	await page.getByRole('button', { name: 'Set up' }).click();
	await page.getByLabel('Current password').last().fill(PASSWORD);
	await page.getByRole('button', { name: 'Continue' }).click();
	await expect(page.getByRole('img', { name: 'QR code for your authenticator app' })).toBeVisible();
	const key = (await page.getByTestId('totp-key').textContent()) ?? '';
	await accessible(page);
	// The previous code stops being accepted when the next half minute begins, so don't start
	// just before one.
	const left = 30_000 - (Date.now() % 30_000);
	if (left < 5000) await page.waitForTimeout(left + 500);
	await page.getByLabel('Code from the app').fill(authenticator(key, -1));
	await page.getByRole('button', { name: 'Turn on' }).click();
	const codes = page.getByRole('list', { name: 'Recovery codes' }).getByRole('listitem');
	await expect(codes).toHaveCount(10);
	const [recovery = ''] = await codes.allTextContents();
	await accessible(page);
	await page.setViewportSize({ width: 375, height: 740 });
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	await page.getByRole('button', { name: 'I have saved them' }).click();
	await expect(page.getByText('10 recovery codes left.')).toBeVisible();
	await accessible(page);

	await signOut(page);
	await page.getByLabel('Username').fill('careful');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByLabel('Code')).toBeFocused();
	await accessible(page);
	await page.getByLabel('Code').fill('000000x');
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByRole('alert')).toContainText("That code isn't right");
	await page.getByLabel('Code').fill(recovery);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByRole('navigation', { name: 'Main' }).first()).toBeVisible();
	await page.goto('/settings');
	await expect(page.getByText('9 recovery codes left.')).toBeVisible();
	await page.context().clearCookies();
	await page.setViewportSize({ width: 1280, height: 720 });

	await signIn(page, 'admin');
	await page.goto('/settings/people');
	await page.getByRole('button', { name: 'Edit careful' }).click();
	await accessible(page);
	await page.getByRole('button', { name: 'Reset two-step sign-in' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Reset' }).click();
	await expect(page.getByText('two-step sign-in', { exact: false })).toHaveCount(0);
	await page.context().clearCookies();
	await signIn(page, 'careful');
});

test('looks up details only once an administrator allows it', async ({ page }) => {
	await signIn(page, 'admin');
	const openDracula = async () => {
		await page.goto('/library?q=Dracula');
		await page.getByRole('link', { name: /Dracula/ }).click();
		await page.getByRole('link', { name: 'Edit details' }).click();
		await expect(page.getByRole('heading', { name: 'Look up details' })).toBeVisible();
	};
	await openDracula();
	await expect(page.getByText('Looking up details online is off.')).toBeVisible();
	await expect(page.getByRole('button', { name: 'Search Open Library' })).toHaveCount(0);

	await page.getByRole('link', { name: 'Libraries', exact: true }).last().click();
	await page.getByLabel('Allow searching Open Library').check();
	await expect(page.getByRole('status')).toContainText('Searching Open Library is on.');
	await accessible(page);

	await openDracula();
	await expect(page.getByText('sends the title and author below to Open Library')).toBeVisible();
	await page.getByRole('button', { name: 'Search Open Library' }).press('Enter');
	await page
		.getByRole('list', { name: 'Matches' })
		.getByRole('button', { name: 'Compare' })
		.click();
	// Gaps are ticked; what the book already says is left alone unless asked.
	await expect(page.getByRole('checkbox', { name: /^Subtitle/ })).toBeChecked();
	await expect(page.getByRole('checkbox', { name: 'Cover' })).toBeChecked();
	await page.getByRole('checkbox', { name: /^Genres/ }).uncheck();
	await expect(page.getByRole('img', { name: 'Cover found on Open Library' })).toBeVisible();
	await accessible(page);
	await page.setViewportSize({ width: 375, height: 740 });
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	await page.setViewportSize({ width: 1280, height: 720 });
	await page.getByRole('button', { name: 'Use chosen details' }).click();
	await expect(page.getByRole('status')).toContainText('Details updated.');
	await expect(page.getByLabel('Subtitle', { exact: true })).toHaveValue('A Mystery Story');
	await expect(page.getByText('Scans leave these alone:')).toContainText('cover');

	// A second source gives an age, which only an administrator's say applies.
	await page.goto('/settings/libraries');
	await page.getByLabel('Allow searching Deutsche Nationalbibliothek').check();
	await expect(page.getByRole('status')).toContainText('Deutsche Nationalbibliothek is on.');
	await openDracula();
	await page.getByLabel('Look in').selectOption({ label: 'Deutsche Nationalbibliothek' });
	await page.getByRole('button', { name: 'Search Deutsche Nationalbibliothek' }).click();
	await expect(page.getByText('Says age 16 and up')).toBeVisible();
	await expect(page.getByRole('heading', { name: 'Suggested age ratings' })).toBeVisible();
	await accessible(page);
	await page.getByRole('button', { name: /^Accept age 16/ }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Age rating of' })).toBeVisible();
	await expect(page.getByLabel('Age rating', { exact: true })).toHaveValue('16');
	// Left unrated, and the source off, for the tests that follow.
	await page.getByLabel('Age rating', { exact: true }).selectOption('');
	await page.getByRole('button', { name: 'Save changes' }).click();
	await expect(page.getByRole('link', { name: 'Edit details' })).toBeVisible();
	await page.goto('/settings/libraries');
	await page.getByLabel('Allow searching Deutsche Nationalbibliothek').uncheck();
	await expect(page.getByRole('status')).toContainText('Deutsche Nationalbibliothek is off.');
});

/** A podcast host on this machine, with one feed of two episodes. */
async function podcastHost() {
	const tone = execFileSync('ffmpeg', [
		...['-v', 'error', '-nostdin', '-f', 'lavfi', '-i', 'sine=duration=60'],
		...['-b:a', '32k', '-f', 'mp3', '-']
	]);
	let base = '';
	const item = (name: string, day: number) =>
		`<item><title>${name}</title><guid>${name}</guid><pubDate>${day} Jun 2025 10:00:00 GMT</pubDate>
		<itunes:duration>60</itunes:duration>
		<description><![CDATA[<p>Notes for ${name}.<script>document.title='taken'</script></p>
		<ul><li><a href="https://example.com/more">Read more</a></li></ul>]]></description>
		<enclosure url="${base}/audio.mp3" type="audio/mpeg" length="${tone.length}"/></item>`;
	const server = createServer((request, response) => {
		if (request.url === '/feed') {
			response.writeHead(200, { 'content-type': 'application/rss+xml' });
			response.end(`<?xml version="1.0"?><rss version="2.0" xmlns:itunes="i"><channel>
				<title>The Night Show</title><itunes:author>Ada Host</itunes:author>
				<description>Talk after dark.</description>
				${item('The first night', 1)}${item('The second night', 2)}</channel></rss>`);
			return;
		}
		const asked = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? '');
		const start = asked ? Number(asked[1]) : 0;
		const end = asked?.[2] ? Math.min(Number(asked[2]) + 1, tone.length) : tone.length;
		response.writeHead(asked ? 206 : 200, {
			'content-type': 'audio/mpeg',
			'content-length': end - start,
			'accept-ranges': 'bytes',
			...(asked && { 'content-range': `bytes ${start}-${end - 1}/${tone.length}` })
		});
		response.end(tone.subarray(start, end));
	});
	await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
	const address = server.address();
	base = `http://127.0.0.1:${typeof address === 'object' ? address?.port : 0}`;
	return { feed: `${base}/feed`, close: () => server.close() };
}

/** A feed whose one episode is only video. */
async function videoHost() {
	const folder = mkdtempSync(join(tmpdir(), 'shelfphonic-video-'));
	const path = join(folder, 'video.webm');
	execFileSync('ffmpeg', [
		...['-v', 'error', '-nostdin', '-f', 'lavfi', '-i', 'testsrc=size=320x180:rate=10:duration=40'],
		...['-f', 'lavfi', '-i', 'sine=duration=40', '-c:v', 'libvpx', '-b:v', '100k'],
		...['-c:a', 'libopus', '-shortest', path]
	]);
	const video = readFileSync(path);
	rmSync(folder, { recursive: true });
	let base = '';
	const server = createServer((request, response) => {
		if (request.url === '/feed') {
			response.writeHead(200, { 'content-type': 'application/rss+xml' });
			response.end(`<?xml version="1.0"?><rss version="2.0"><channel>
				<title>The Picture Show</title><description>To watch.</description>
				<item><title>In colour</title><guid>colour</guid>
				<enclosure url="${base}/video.webm" type="video/webm" length="${video.length}"/></item>
				</channel></rss>`);
			return;
		}
		const asked = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? '');
		const start = asked ? Number(asked[1]) : 0;
		const end = asked?.[2] ? Math.min(Number(asked[2]) + 1, video.length) : video.length;
		response.writeHead(asked ? 206 : 200, {
			'content-type': 'video/webm',
			'content-length': end - start,
			'accept-ranges': 'bytes',
			...(asked && { 'content-range': `bytes ${start}-${end - 1}/${video.length}` })
		});
		response.end(video.subarray(start, end));
	});
	await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
	const address = server.address();
	base = `http://127.0.0.1:${typeof address === 'object' ? address?.port : 0}`;
	return { feed: `${base}/feed`, close: () => server.close() };
}

test('shows a podcast episode that is video', async ({ page }) => {
	const host = await videoHost();
	try {
		await signIn(page, 'admin');
		await page.goto('/podcasts');
		await page.getByRole('button', { name: 'Add a podcast' }).click();
		await page.getByLabel('Feed address').fill(host.feed);
		await page.getByRole('button', { name: 'Subscribe' }).click();
		const episode = page.getByRole('listitem').filter({ hasText: 'In colour' });
		await expect(episode.getByText('Video', { exact: true })).toBeVisible({ timeout: 20_000 });
		const screen = page.getByLabel('Episode video');
		await expect(screen).toBeHidden();

		await episode.getByRole('button', { name: 'Play In colour' }).click();
		await expect(screen).toBeVisible();
		const bar = page.getByRole('region', { name: 'Player' });
		const position = bar.getByLabel('Position');
		const seconds = async () => Number(await position.inputValue()) / 1000;
		await expect.poll(seconds).toBeGreaterThanOrEqual(1);
		expect(await screen.evaluate((v: HTMLVideoElement) => v.videoWidth)).toBe(320);
		await position.fill('20000');
		await expect.poll(seconds).toBeGreaterThanOrEqual(21);
		await accessible(page);

		// A click on the picture pauses, and the sound goes on when it is put away.
		await screen.click();
		await expect(bar.getByRole('button', { name: 'Play', exact: true })).toBeVisible();
		await screen.click();
		await page.getByRole('button', { name: 'Hide video' }).click();
		await expect(screen).toBeHidden();
		const before = await seconds();
		await expect.poll(seconds).toBeGreaterThan(before + 1);
		await page.getByRole('button', { name: 'Show video' }).click();
		await expect(screen).toBeVisible();

		await page.setViewportSize({ width: 320, height: 700 });
		const box = await screen.boundingBox();
		const under = await bar.boundingBox();
		expect(box!.y + box!.height).toBeLessThanOrEqual(under!.y);
		await accessible(page);
		await page.setViewportSize({ width: 1280, height: 720 });

		await bar.getByRole('button', { name: 'Close player' }).click();
		await expect(screen).toBeHidden();
		await page.getByRole('button', { name: 'Remove podcast' }).click();
		await page.getByRole('dialog').getByRole('button', { name: 'Remove podcast' }).click();
		await expect(page).toHaveURL('/podcasts');
	} finally {
		host.close();
	}
});

test('subscribes to a podcast, plays it and keeps the place', async ({ page }) => {
	const host = await podcastHost();
	try {
		await signIn(page, 'admin');
		await page.getByRole('link', { name: 'Podcasts' }).first().click();
		await expect(page.getByText('No podcasts yet.')).toBeVisible();
		await accessible(page);

		await page.getByRole('button', { name: 'Add a podcast' }).click();
		await page.getByLabel('Feed address').fill(`${host.feed}-wrong`);
		await page.getByRole('button', { name: 'Subscribe' }).click();
		await expect(page.getByRole('alert')).toBeVisible();
		await page.getByLabel('Feed address').fill(host.feed);
		await page.getByLabel('Download new episodes').check();
		await accessible(page);
		await page.getByRole('button', { name: 'Subscribe' }).click();

		await expect(page.getByRole('heading', { level: 1, name: 'The Night Show' })).toBeVisible();
		const newest = page.getByRole('listitem').filter({ hasText: 'The second night' });
		await expect(newest.getByText('On the server')).toBeVisible({ timeout: 20_000 });
		const older = page.getByRole('listitem').filter({ hasText: 'The first night' });
		await older.getByRole('button', { name: 'Show notes' }).click();
		await expect(older.getByText('Notes for The first night.')).toBeVisible();
		await expect(older.getByRole('link', { name: 'Read more' })).toHaveAttribute('rel', /noopener/);
		await accessible(page);

		// Played from the podcast's own server, through this one.
		await older.getByRole('button', { name: 'Play The first night' }).click();
		const bar = page.getByRole('region', { name: 'Player' });
		const position = bar.getByLabel('Position');
		const seconds = async () => Number(await position.inputValue()) / 1000;
		await expect.poll(seconds).toBeGreaterThanOrEqual(1);
		await position.fill('30000');
		await expect.poll(seconds).toBeGreaterThanOrEqual(31);
		await bar.getByRole('button', { name: 'Pause' }).click();
		await expect(older.getByRole('button', { name: 'Resume The first night' })).toBeVisible();
		await expect(older).toContainText('left');

		await page.goto('/');
		await expect(page.getByRole('heading', { name: 'Continue listening' })).toBeVisible();
		await expect(page.getByText('The first night')).toBeVisible();
		await accessible(page);
		await page.getByRole('button', { name: 'Continue', exact: true }).click();
		await expect.poll(seconds).toBeGreaterThanOrEqual(31);
		await bar.getByRole('button', { name: 'Close player' }).click();

		// A browser that can't play it gets it converted, though the server has no copy.
		const unreadable = { contentType: 'audio/mpeg', body: 'not really audio' };
		await page.route('**/episodes/*/stream', (route) => route.fulfill(unreadable));
		const converted = page.waitForRequest(/\/episodes\/[^/]+\/converted\?start_ms=/);
		await page.getByRole('button', { name: 'Continue', exact: true }).click();
		await converted;
		await expect.poll(seconds, { timeout: 15_000 }).toBeGreaterThanOrEqual(33);
		// The length is what the server measured, not the sixty seconds of the feed.
		await expect
			.poll(async () => Number(await position.getAttribute('max')))
			.toBeGreaterThan(59_000);
		await bar.getByRole('button', { name: 'Close player' }).click();
		await page.unroute('**/episodes/*/stream');

		await page.goto('/settings/listening');
		await expect(page.getByRole('link', { name: /The first night/ }).first()).toBeVisible();
		await accessible(page);

		await page.goto('/podcasts');
		const exported = page.waitForEvent('download');
		await page.getByRole('link', { name: 'Export OPML' }).click();
		expect((await exported).suggestedFilename()).toBe('podcasts.opml');
		await page.getByLabel('OPML file').setInputFiles({
			name: 'mine.opml',
			mimeType: 'text/x-opml',
			buffer: Buffer.from(`<opml><body><outline xmlUrl="${host.feed}"/></body></opml>`)
		});
		await expect(page.getByRole('status')).toContainText('1 was here already.');
		await accessible(page);

		await page.setViewportSize({ width: 360, height: 780 });
		await page.getByRole('link', { name: /The Night Show/ }).click();
		await newest.getByRole('button', { name: 'Mark as played' }).click();
		await expect(newest.getByText('Played', { exact: true })).toBeVisible();
		expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
			360
		);
		await accessible(page);
		await newest.getByRole('button', { name: 'Remove download' }).click();
		await expect(newest.getByRole('button', { name: 'Download to server' })).toBeVisible();

		await page.getByRole('button', { name: 'Remove podcast' }).click();
		await page.getByRole('dialog').getByRole('button', { name: 'Remove podcast' }).click();
		await expect(page).toHaveURL('/podcasts');
		await expect(page.getByText('No podcasts yet.')).toBeVisible();
	} finally {
		host.close();
	}
});

/** The app at the address passkeys and the sign-in provider are set up for. */
const atHome = (baseURL: string | undefined, path: string) =>
	(baseURL ?? '').replace('127.0.0.1', 'localhost') + path;

/** The account's own button, above the list of devices with theirs. */
const signOut = (page: Page) =>
	page.getByRole('button', { name: 'Sign out', exact: true }).first().click();

async function fits(page: Page) {
	await page.setViewportSize({ width: 375, height: 740 });
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	await accessible(page);
	await page.setViewportSize({ width: 1280, height: 720 });
}

async function signInAtHome(page: Page, baseURL: string | undefined) {
	await page.goto(atHome(baseURL, '/login'));
	await page.getByLabel('Username').fill('admin');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Sign in', exact: true }).click();
	await expect(page.getByRole('navigation', { name: 'Main' }).first()).toBeVisible();
}

test('adds a passkey, signs in with it and removes it', async ({ page, baseURL }) => {
	const browser = await page.context().newCDPSession(page);
	await browser.send('WebAuthn.enable');
	await browser.send('WebAuthn.addVirtualAuthenticator', {
		options: {
			protocol: 'ctap2',
			transport: 'internal',
			hasResidentKey: true,
			hasUserVerification: true,
			isUserVerified: true,
			automaticPresenceSimulation: true
		}
	});
	await signInAtHome(page, baseURL);
	await page.goto(atHome(baseURL, '/settings'));
	await page.getByRole('button', { name: 'Add a passkey' }).click();
	const name = page.getByLabel('Passkey name');
	await expect(name).toBeFocused();
	await name.fill('Test laptop');
	await page.getByLabel('Current password').last().fill('not the password');
	await page.getByRole('button', { name: 'Create passkey' }).click();
	await expect(page.getByRole('alert')).toContainText("isn't right");
	await page.getByLabel('Current password').last().fill(PASSWORD);
	await accessible(page);
	await page.getByRole('button', { name: 'Create passkey' }).press('Enter');
	await expect(page.getByRole('status')).toContainText('Passkey added.');
	const list = page.getByRole('list', { name: 'Your passkeys' });
	await expect(list).toContainText('Test laptop');

	await page.getByRole('button', { name: 'Rename Test laptop' }).click();
	await page.getByLabel('Name', { exact: true }).fill('Desk key');
	await page.getByRole('button', { name: 'Save name' }).click();
	await expect(list).toContainText('Desk key');
	await accessible(page);
	await fits(page);

	await signOut(page);
	const passkey = page.getByRole('button', { name: 'Sign in with a passkey' });
	await expect(passkey).toBeVisible();
	await accessible(page);
	await passkey.press('Enter');
	await expect(page.getByRole('navigation', { name: 'Main' }).first()).toBeVisible();

	await page.goto(atHome(baseURL, '/settings'));
	await expect(list).toContainText('last used');
	await page.getByRole('button', { name: 'Remove Desk key' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Remove passkey' }).click();
	await expect(page.getByRole('status')).toContainText('Desk key is removed.');
	await expect(list).toBeHidden();

	// Somewhere else than the public address, it says where to go.
	await page.context().clearCookies();
	await signIn(page, 'admin');
	await page.goto('/settings');
	await expect(page.getByText('Open Shelfphonic there to add one.')).toBeVisible();
});

test('signs in through a provider once the account is linked', async ({ page, baseURL }) => {
	const issuer = readFileSync(join(import.meta.dirname, '.issuer'), 'utf8');
	await signInAtHome(page, baseURL);
	await page.goto(atHome(baseURL, '/settings/sign-in'));
	await expect(page.getByText(atHome(baseURL, '/api/v1/auth/oidc/callback'))).toBeVisible();
	await page.getByLabel('Issuer address').fill(`${issuer}/nowhere`);
	await page.getByLabel('Client ID').fill('shelfphonic');
	await page.getByLabel('Client secret', { exact: true }).fill('from the provider');
	await page.getByLabel('Button label').fill('Home login');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('alert')).toContainText("couldn't be read");
	await page.getByLabel('Issuer address').fill(issuer);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toContainText('Saved.');
	await accessible(page);
	await fits(page);

	await page.goto(atHome(baseURL, '/settings'));
	await page.getByRole('button', { name: 'Link account' }).click();
	await page.getByLabel('Current password').last().fill(PASSWORD);
	await page.getByRole('button', { name: 'Continue to Home login' }).click();
	await page.getByRole('link', { name: 'Agree' }).click();
	await expect(page.getByRole('status')).toContainText('Your account is linked.');
	await expect(page.getByText('grace@example.com')).toBeVisible();
	await accessible(page);
	await fits(page);

	await signOut(page);
	const provider = page.getByRole('link', { name: 'Sign in with Home login' });
	await expect(provider).toBeVisible();
	await accessible(page);
	await provider.click();
	await page.getByRole('link', { name: 'Agree' }).click();
	await expect(page.getByRole('navigation', { name: 'Main' }).first()).toBeVisible();
	await expect(page).toHaveURL(atHome(baseURL, '/'));

	await page.goto(atHome(baseURL, '/settings'));
	await page.getByRole('button', { name: 'Unlink' }).click();
	await page.getByLabel('Current password').last().fill(PASSWORD);
	await page.getByRole('button', { name: 'Unlink account' }).click();
	await expect(page.getByRole('status')).toContainText('Unlinked.');
	await signOut(page);

	// Nobody is linked to that person now, and it says what to do.
	await provider.click();
	await page.getByRole('link', { name: 'Agree' }).click();
	await expect(page.getByRole('alert')).toContainText('No account here is linked');
	await accessible(page);

	// The page that asks for a two-step code after the provider.
	await page.goto(atHome(baseURL, '/login?sso=code'));
	await page.getByLabel('Code').fill('123456');
	await accessible(page);
	await page.getByRole('button', { name: 'Sign in', exact: true }).click();
	await expect(page.getByRole('alert')).toContainText('took too long');
	await expect(page.getByLabel('Username')).toBeVisible();

	await signInAtHome(page, baseURL);
	await page.goto(atHome(baseURL, '/settings/sign-in'));
	await page.getByRole('button', { name: 'Remove provider' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Remove' }).click();
	await expect(page.getByRole('status')).toContainText('The provider is removed.');
});

test.describe('kept on this device', () => {
	/** A sign-in of its own, as another device would have. */
	async function device(request: APIRequestContext) {
		const answer = await request.post('/api/v1/auth/login', {
			data: { username: 'admin', password: PASSWORD, token_delivery: 'body' }
		});
		const headers = { authorization: `Bearer ${(await answer.json()).access_token}` };
		const get = async (path: string) =>
			(await request.get(`/api/v1${path}`, { headers })).json() as Promise<never>;
		return {
			headers,
			get,
			async work(title: string) {
				const found: { items: { id: string; title: string }[] } = await get(
					`/works?q=${encodeURIComponent(title)}`
				);
				const id = found.items.find((w) => w.title === title)!.id;
				const work: { id: string; editions: { id: string }[] } = await get(`/works/${id}`);
				return { id, edition: work.editions[0]!.id };
			}
		};
	}

	/** How many items, addresses and pieces the browser holds. */
	const stored = (page: Page) =>
		page.evaluate(
			() =>
				new Promise<number[]>((resolve) => {
					const opening = indexedDB.open('shelfphonic-kept');
					opening.onsuccess = () => {
						const names = ['items', 'parts', 'chunks'];
						const transaction = opening.result.transaction(names);
						const counts = names.map((name) => transaction.objectStore(name).count());
						transaction.oncomplete = () => {
							opening.result.close();
							resolve(counts.map((c) => c.result));
						};
					};
				})
		);

	const kept = /^Kept on this device,/;

	async function keep(page: Page, path: string) {
		await page.goto(path);
		await page.getByRole('button', { name: 'Keep on this device' }).click();
		await expect(page.getByText(kept)).toBeVisible({ timeout: 20_000 });
	}

	async function ready(page: Page) {
		await signIn(page, 'admin');
		await page.evaluate(() => navigator.serviceWorker.ready);
		await expect.poll(() => page.evaluate(() => !!navigator.serviceWorker.controller)).toBe(true);
	}

	test('plays an audiobook with no connection, and the newest place wins', async ({
		page,
		context,
		request
	}) => {
		const other = await device(request);
		const alice = await other.work('Alice');
		const progress = `/editions/${alice.edition}/progress`;
		const elsewhere = (position_ms: number) =>
			request.put(`/api/v1${progress}`, { headers: other.headers, data: { position_ms } });
		const onServer = async () =>
			((await other.get(progress)) as { position_ms: number }).position_ms / 1000;
		await elsewhere(60_000);

		await ready(page);
		await keep(page, `/book/${alice.id}`);
		await accessible(page);
		await page.getByRole('link', { name: 'On this device', exact: true }).click();
		await expect(page.getByRole('list', { name: 'Kept on this device' })).toContainText('Alice');
		await accessible(page);

		await context.setOffline(true);
		await page.reload();
		await expect(page).toHaveURL('/downloads');
		await expect(page.getByText("You're offline.")).toBeVisible();
		await accessible(page);
		// Any other address leads here, too.
		await page.goto('/library');
		await expect(page).toHaveURL('/downloads');

		const streamed = page.waitForResponse((r) => r.url().endsWith('/stream'));
		await page.getByRole('button', { name: 'Play Alice' }).click();
		const answer = await streamed;
		expect(answer.fromServiceWorker()).toBe(true);
		expect(answer.status()).toBe(206);
		expect(answer.headers()['content-security-policy']).toContain('sandbox');
		const bar = page.getByRole('region', { name: 'Player' });
		const position = bar.getByLabel('Position');
		const seconds = async () => Number(await position.inputValue()) / 1000;
		// It opens where the copy was made, and going back stays gone back.
		await expect.poll(seconds).toBeGreaterThanOrEqual(60);
		await position.fill('38000');
		await expect(bar).toContainText('The Pool of Tears', { timeout: 10_000 });
		await expect.poll(seconds).toBeGreaterThanOrEqual(41);
		await position.fill('10000');
		await expect(bar).toContainText('The Rabbit-Hole');
		await expect.poll(seconds).toBeGreaterThanOrEqual(11);
		await bar.getByRole('button', { name: 'Pause' }).click();
		expect(await onServer()).toBe(60);

		await context.setOffline(false);
		await expect.poll(onServer, { timeout: 20_000 }).toBeLessThan(20);
		await expect(page.getByText("You're offline.")).toBeHidden();

		// Somewhere else was more recent than what was heard here without a connection.
		await context.setOffline(true);
		await position.fill('20000');
		await page.waitForTimeout(1000);
		await elsewhere(70_000);
		await context.setOffline(false);
		await expect
			.poll(() => page.evaluate(() => Object.values(localStorage).join()))
			.not.toContain('position_ms');
		expect(await onServer()).toBe(70);
		await bar.getByRole('button', { name: 'Close player' }).click();
	});

	test('reads an EPUB, a comic and a PDF with no connection', async ({
		page,
		context,
		request
	}) => {
		const other = await device(request);
		const [book, comic, paper] = [
			await other.work('Hostile'),
			await other.work('Comic'),
			await other.work('Paper')
		];
		for (const { edition } of [book, comic, paper]) {
			await request.delete(`/api/v1/editions/${edition}/reading`, { headers: other.headers });
		}
		const away: string[] = [];
		page.on('request', (r) => void (r.url().includes('tracker.invalid') && away.push(r.url())));
		const marks = `/api/v1/editions/${book.edition}/annotations`;
		const made = await request.post(marks, {
			headers: other.headers,
			data: {
				kind: 'highlight',
				colour: 'blue',
				note: 'Read on the train',
				anchor: {
					chapter: 1,
					chapter_path: 'two.xhtml',
					start: 0,
					end: 15,
					quote: 'The Second Part'
				}
			}
		});
		const { id: marked } = (await made.json()) as { id: string };

		await ready(page);
		for (const { id } of [book, comic, paper]) await keep(page, `/book/${id}`);
		await context.setOffline(true);
		await page.goto('/downloads');
		await expect(page.getByRole('list', { name: 'Kept on this device' })).toContainText('Comic');

		await page.getByRole('link', { name: 'Read Hostile' }).click();
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		await expect(frame.getByRole('heading', { name: 'The First Part' })).toBeVisible();
		await expect(frame.locator('script, iframe, object, video, form, input, svg')).toHaveCount(0);
		await expect(frame.getByText('Styled from within.')).toHaveCSS('font-style', 'italic');
		await page.getByRole('button', { name: 'Contents' }).click();
		await page.getByRole('button', { name: 'The Second Part' }).click();
		await expect
			.poll(() => frame.getByAltText('A dot').evaluate((i: HTMLImageElement) => i.naturalWidth))
			.toBe(120);
		await expect(page).toHaveTitle('Hostile – Shelfphonic');
		await accessible(page);
		// What was marked is here too.
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		await expect(page.getByText('Read on the train')).toBeVisible();
		await expect(page.getByText("You're offline. Changes are saved")).toBeVisible();
		await accessible(page);
		await page.getByRole('button', { name: 'Close notes and highlights' }).click();
		await page.getByRole('link', { name: 'Back to the book' }).click();
		await expect(page.getByRole('heading', { level: 1, name: 'Hostile' })).toBeVisible();

		await page.getByRole('link', { name: 'On this device', exact: true }).click();
		await page.getByRole('link', { name: 'Read Comic' }).click();
		const image = page.getByRole('img', { name: /^Page 1 of 5/ });
		await expect.poll(() => image.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(600);
		await page.getByRole('button', { name: 'Next page' }).click();
		await page.getByRole('link', { name: 'Back to the book' }).click();

		await page.getByRole('link', { name: 'On this device', exact: true }).click();
		await page.getByRole('link', { name: 'Read Paper' }).click();
		const canvas = page.locator('#content canvas');
		await expect(canvas).toHaveAttribute('data-page', '1');
		await page.getByRole('button', { name: 'Next page' }).click();
		await expect(canvas).toHaveAttribute('data-page', '2');
		await expect(page.getByText('Words on the second page')).toBeAttached();
		const shade = () =>
			canvas.evaluate((element: HTMLCanvasElement) => {
				const [x, y] = [(element.width * 300) / 612, element.height - (element.height * 300) / 792];
				return element.getContext('2d')!.getImageData(x, y, 1, 1).data[0];
			});
		await expect.poll(shade).toBe(0);
		expect(away).toEqual([]);

		await context.setOffline(false);
		const place = async (edition: string) =>
			((await other.get(`/editions/${edition}/reading`)) as { location: string } | null)?.location;
		await expect.poll(() => place(paper.edition), { timeout: 20_000 }).toBe('2');
		await expect.poll(() => place(book.edition)).toMatch(/^1:/);
		await expect.poll(() => place(comic.edition)).toBe('2');
		await request.delete(`${marks}/${marked}`, { headers: other.headers });
	});

	test('marks kept books with no connection, and sends it all later', async ({
		page,
		context,
		request
	}) => {
		const other = await device(request);
		const [book, comic, alice] = [
			await other.work('Hostile'),
			await other.work('Comic'),
			await other.work('Alice')
		];
		const marks = `/api/v1/editions/${book.edition}/annotations`;
		const pages = `/api/v1/editions/${comic.edition}/annotations`;
		const heard = `/api/v1/editions/${alice.edition}/bookmarks`;
		type Kept = { id: string; note: string; colour: string | null; page: number | null };
		const listed = async (path: string) =>
			(await (await request.get(path, { headers: other.headers })).json()) as Kept[];
		const make = async (quote: string, note: string) => {
			const made = await request.post(marks, {
				headers: other.headers,
				data: {
					kind: 'highlight',
					colour: 'blue',
					note,
					anchor: {
						chapter: 1,
						chapter_path: 'two.xhtml',
						start: 0,
						end: quote.length,
						quote
					}
				}
			});
			return ((await made.json()) as Kept).id;
		};
		for (const path of [marks, pages]) {
			for (const { id } of await listed(path)) {
				await request.delete(`${path}/${id}`, { headers: other.headers });
			}
		}
		for (const { edition } of [book, comic]) {
			await request.delete(`/api/v1/editions/${edition}/reading`, { headers: other.headers });
		}
		const shared = await make('The Second Part', 'Start');
		const doomed = await make('Second paragraph 1.', '');

		await ready(page);
		for (const { id } of [book, comic, alice]) await keep(page, `/book/${id}`);
		await context.setOffline(true);
		await page.goto('/downloads');
		await page.getByRole('link', { name: 'Read Hostile' }).click();
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		await expect(frame.getByRole('heading', { name: 'The First Part' })).toBeVisible();

		// A new highlight with a note, and changes to what was there.
		await frame.getByText('Styled from within.').selectText();
		const selected = page.getByRole('group', { name: 'Selected text' });
		await selected.getByRole('button', { name: 'Highlight green' }).click();
		await expect(frame.locator('reader-mark[data-colour="green"]')).toHaveText(
			'Styled from within.'
		);
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		const list = page.getByRole('list', { name: 'Notes and highlights' });
		const item = (text: string) => list.getByRole('listitem').filter({ hasText: text });
		const write = async (text: string, button: 'Add note' | 'Edit note', note: string) => {
			await item(text).getByRole('button', { name: button }).click();
			// The note being edited no longer shows the words it was found by.
			await list.getByRole('textbox', { name: 'Note' }).fill(note);
			await list.getByRole('button', { name: 'Save note' }).click();
		};
		await write('Styled from within.', 'Add note', 'Made in a tunnel');
		await write('The Second Part', 'Edit note', 'Written here');
		await item('Second paragraph 1.').getByRole('button', { name: 'Remove' }).click();
		await expect(item('Second paragraph 1.')).toHaveCount(0);
		await page.getByRole('button', { name: 'Bookmark this page' }).click();
		await expect(list.getByRole('listitem')).toHaveCount(3);
		await expect(item('Styled from within.').first()).toContainText('Waiting to be sent');
		await accessible(page);

		// Nothing is lost by leaving and coming back, still without a connection.
		await page.reload();
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		await expect(item('Made in a tunnel')).toContainText('Waiting to be sent');
		await expect(list.getByRole('listitem')).toHaveCount(3);
		await page.getByRole('button', { name: 'Close notes and highlights' }).click();

		await page.getByRole('link', { name: 'Back to the book' }).click();
		await page.getByRole('link', { name: 'On this device', exact: true }).click();
		await page.getByRole('link', { name: 'Read Comic' }).click();
		await page.getByRole('button', { name: 'Bookmarks' }).click();
		await page.getByRole('button', { name: 'Bookmark this page' }).click();
		await expect(page.getByText('This page is bookmarked.')).toBeVisible();
		await page.getByRole('button', { name: 'Close bookmarks' }).click();
		await page.getByRole('link', { name: 'Back to the book' }).click();

		await page.getByRole('link', { name: 'On this device', exact: true }).click();
		await page.getByRole('button', { name: 'Play Alice' }).click();
		const bar = page.getByRole('region', { name: 'Player' });
		await bar.getByRole('button', { name: 'Pause' }).click();
		await bar.getByLabel('Position').fill('20000');
		await bar.getByRole('button', { name: 'Bookmarks' }).click();
		await page.getByLabel('Name for 0:20').fill('Heard in a tunnel');
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		// Beside what was saved with the copy.
		await expect(
			page
				.getByRole('list', { name: 'Saved bookmarks' })
				.getByRole('button', { name: /^Heard in a/ })
		).toBeVisible();
		await page.keyboard.press('Escape');

		// Meanwhile, another device changes one of the notes too.
		await request.patch(`${marks}/${shared}`, {
			headers: other.headers,
			data: { note: 'Written there' }
		});
		expect(await listed(pages)).toEqual([]);
		await context.setOffline(false);

		await expect.poll(async () => (await listed(pages)).map((a) => a.page)).toEqual([1]);
		const sent = await listed(marks);
		expect(sent.map((a) => a.note).sort()).toEqual([
			'',
			'Made in a tunnel',
			'Written there\n\n---\n\nWritten here'
		]);
		expect(sent.map((a) => a.id)).not.toContain(doomed);
		await expect
			.poll(async () => (await listed(heard)) as unknown)
			.toContainEqual(expect.objectContaining({ seconds: 20, title: 'Heard in a tunnel' }));

		// A change to what another device removed is not saved, and what was written is shown.
		await bar.getByRole('button', { name: 'Close player' }).click();
		await page.goto(`/book/${book.id}/read/${book.edition}`);
		await page.getByRole('button', { name: 'Notes and highlights' }).click();
		await expect(item('Written there')).toBeVisible();
		await context.setOffline(true);
		await write('Written there', 'Edit note', 'Too late');
		await request.delete(`${marks}/${shared}`, { headers: other.headers });
		await context.setOffline(false);
		await expect(page.getByText('It was removed on another device')).toBeVisible();
		await expect(page.getByText('“Too late”')).toBeVisible();
		await expect(item('Written there')).toHaveCount(0);
		await accessible(page);
		await page.getByRole('button', { name: 'Dismiss' }).click();
		await expect(page.getByText('“Too late”')).toBeHidden();

		for (const path of [marks, pages]) {
			for (const { id } of await listed(path)) {
				await request.delete(`${path}/${id}`, { headers: other.headers });
			}
		}
		await request.delete(`${heard}/20`, { headers: other.headers });
	});

	test('scrolls a kept book in your own font with no connection', async ({
		page,
		context,
		request
	}) => {
		const other = await device(request);
		const book = await other.work('Hostile');
		await request.delete(`/api/v1/editions/${book.edition}/reading`, { headers: other.headers });
		await ready(page);
		await keep(page, `/book/${book.id}`);
		await page.goto('/downloads');
		await page.getByRole('link', { name: 'Read Hostile' }).click();
		const frame = page.frameLocator('iframe[title="Text of the book"]');
		const body = frame.locator('body');
		await expect(frame.getByRole('heading', { name: 'The First Part' })).toBeVisible();
		await page.getByRole('button', { name: 'Display settings' }).click();
		await page.getByText('Scrolling', { exact: true }).click();
		await page
			.getByLabel(/^Add a font/)
			.setInputFiles(
				join(
					import.meta.dirname,
					'../node_modules/pdfjs-dist/standard_fonts/LiberationSans-Regular.ttf'
				)
			);
		const loaded = () =>
			body.evaluate((b) => Array.from(b.ownerDocument.fonts, (face) => face.status));
		await expect.poll(loaded).toEqual(['loaded']);
		await page.getByRole('button', { name: 'Close display settings' }).click();

		await context.setOffline(true);
		await page.goto('/downloads');
		await page.getByRole('link', { name: 'Read Hostile' }).click();
		await expect(frame.getByRole('heading', { name: 'The First Part' })).toBeVisible();
		await expect(body).toHaveCSS('font-family', /^"?own-/);
		await expect.poll(loaded).toEqual(['loaded']);
		await expect(frame.getByRole('heading', { name: 'The Second Part' })).toBeAttached();
		await page.getByRole('button', { name: 'Display settings' }).click();
		await expect(page.getByText("Fonts can be added and removed once you're back.")).toBeVisible();
		await page.getByRole('button', { name: 'Close display settings' }).click();
		await context.setOffline(false);

		const listed = await request.get('/api/v1/fonts', { headers: other.headers });
		for (const { id } of (await listed.json()) as { id: string }[]) {
			await request.delete(`/api/v1/fonts/${id}`, { headers: other.headers });
		}
		await request.delete(`/api/v1/editions/${book.edition}/reading`, { headers: other.headers });
	});

	test('pauses, resumes and cancels a download, and says when there is no room', async ({
		page,
		context,
		request
	}) => {
		const alice = await (await device(request)).work('Alice');
		const ranges: string[] = [];
		context.on('request', (r) => {
			const range = r.headers()['range'];
			if (r.url().endsWith('/content') && range) ranges.push(range);
		});
		await ready(page);
		await page.goto(`/book/${alice.id}`);
		const slow = await context.newCDPSession(page);
		const throughput = (bytes: number) =>
			slow.send('Network.emulateNetworkConditions', {
				offline: false,
				latency: 0,
				downloadThroughput: bytes,
				uploadThroughput: -1
			});
		await throughput(30_000);
		await page.getByRole('button', { name: 'Keep on this device' }).click();
		const bar = page.getByRole('progressbar', { name: 'Keeping Alice on this device' });
		const percent = async () => Number(await bar.getAttribute('aria-valuenow'));
		await expect.poll(percent).toBeGreaterThan(5);
		await accessible(page);
		await page.getByRole('button', { name: 'Pause downloading Alice' }).click();
		await expect(page.getByText(/^Stopped at/)).toBeVisible();
		await page.reload();
		await expect(page.getByText(/^Stopped at/)).toBeVisible();
		expect(await percent()).toBeGreaterThan(5);
		await throughput(-1);
		await page.getByRole('button', { name: 'Resume downloading Alice' }).click();
		await expect(page.getByText(kept)).toBeVisible({ timeout: 20_000 });
		expect(ranges.join()).toMatch(/^bytes=[1-9]\d*-/);
		await page.getByRole('button', { name: /^Remove from this device/ }).click();
		await expect(page.getByRole('button', { name: 'Keep on this device' })).toBeVisible();

		await throughput(30_000);
		await page.getByRole('button', { name: 'Keep on this device' }).click();
		await expect.poll(percent).toBeGreaterThan(0);
		await page.getByRole('button', { name: 'Cancel downloading Alice' }).click();
		await expect(page.getByRole('button', { name: 'Keep on this device' })).toBeVisible();
		await throughput(-1);
		await expect.poll(() => stored(page)).toEqual([0, 0, 0]);

		// The browser says there is little room: refused before anything is fetched.
		await page.evaluate(() => {
			navigator.storage.estimate = () => Promise.resolve({ quota: 1000, usage: 0 });
		});
		await page.getByRole('button', { name: 'Keep on this device' }).click();
		await expect(page.getByRole('alert')).toContainText('not enough space');
		await accessible(page);
		await page.getByRole('button', { name: 'Cancel downloading Alice' }).click();

		// The disk fills up on the way, so that not even that can be written down. Chrome only
		// lets a quota be set before anything is stored, so the refusal is made here.
		const comic = await (await device(request)).work('Comic');
		await page.goto(`/book/${comic.id}`);
		await page.evaluate(() => {
			const put = IDBObjectStore.prototype.put;
			let full = false;
			IDBObjectStore.prototype.put = function (...args: Parameters<typeof put>) {
				full ||= this.name === 'chunks';
				if (full && !(window as { room?: boolean }).room) {
					throw new DOMException('full', 'QuotaExceededError');
				}
				return put.apply(this, args);
			};
		});
		await page.getByRole('button', { name: 'Keep on this device' }).click();
		await expect(page.getByRole('alert')).toContainText('not enough space');
		await page.evaluate(() => ((window as { room?: boolean }).room = true));
		await page.getByRole('button', { name: 'Resume downloading Comic' }).click();
		await expect(page.getByText(kept)).toBeVisible({ timeout: 20_000 });
		await slow.detach();
	});

	test('keeps copies to the account that made them, and only while it may', async ({
		page,
		context,
		request
	}) => {
		const admin = await device(request);
		const alice = await admin.work('Alice');
		const libraries: { id: string; name: string }[] = await admin.get('/libraries');
		const made = await request.post('/api/v1/users', {
			headers: admin.headers,
			data: {
				username: 'keeper',
				password: PASSWORD,
				role: 'user',
				can_download: true,
				can_edit: false,
				all_libraries: false,
				can_manage_podcasts: false,
				library_ids: [libraries.find((l) => l.name === 'Classics')!.id]
			}
		});
		const keeper = ((await made.json()) as { id: string }).id;
		const patch = async (data: object) =>
			expect(
				(await request.patch(`/api/v1/users/${keeper}`, { headers: admin.headers, data })).ok()
			).toBe(true);
		const downloads = async () => {
			await page.goto('/downloads');
			await expect(page.getByRole('heading', { level: 1, name: 'On this device' })).toBeVisible();
		};
		const nothing = () => expect(page.getByText('Nothing is kept here yet.')).toBeVisible();

		await ready(page);
		await keep(page, `/book/${alice.id}`);
		const stream = (await page.evaluate(
			() =>
				new Promise((resolve) => {
					const opening = indexedDB.open('shelfphonic-kept');
					opening.onsuccess = () => {
						const all = opening.result.transaction('parts').objectStore('parts').getAll();
						all.onsuccess = () => {
							opening.result.close();
							resolve(all.result.find((p) => p.key.endsWith('/stream')).key);
						};
					};
				})
		)) as string;

		// Signing out leaves nothing behind, and the next account sees nothing.
		await page.goto('/settings');
		await page.getByRole('button', { name: 'Sign out' }).first().click();
		await expect(page).toHaveURL('/login');
		await expect.poll(() => stored(page)).toEqual([0, 0, 0]);
		await signIn(page, 'keeper');
		await downloads();
		await nothing();
		await accessible(page);

		// A sign-in ended from elsewhere removes them as well.
		await keep(page, `/book/${alice.id}`);
		await patch({ password: `${PASSWORD}!` });
		await page.reload();
		await expect(page).toHaveURL(/\/login/);
		await expect.poll(() => stored(page)).toEqual([0, 0, 0]);
		await patch({ password: PASSWORD });

		// Another account signing in over a copy that was never signed out removes it.
		await signIn(page, 'keeper');
		await keep(page, `/book/${alice.id}`);
		await context.clearCookies();
		await context.setOffline(true);
		await context.setOffline(false);
		await signIn(page, 'admin');
		await downloads();
		await nothing();
		expect((await stored(page))[0]).toBe(0);
		await page.goto('/settings');
		await page.getByRole('button', { name: 'Sign out' }).first().click();
		await expect(page).toHaveURL('/login');

		// The browser dropping part of a copy is noticed.
		await signIn(page, 'keeper');
		await keep(page, `/book/${alice.id}`);
		await page.evaluate(
			() =>
				new Promise<void>((resolve) => {
					const opening = indexedDB.open('shelfphonic-kept');
					opening.onsuccess = () => {
						const transaction = opening.result.transaction('chunks', 'readwrite');
						transaction.objectStore('chunks').clear();
						transaction.oncomplete = () => resolve(opening.result.close());
					};
				})
		);
		await downloads();
		await expect(page.getByRole('alert')).toContainText('removed part of this copy');
		await accessible(page);
		await page.getByRole('button', { name: 'Download again Alice' }).click();
		await expect(page.getByText(kept)).toBeVisible({ timeout: 20_000 });

		// Or all of it.
		await page.evaluate(
			() =>
				new Promise<void>((resolve) => {
					const opening = indexedDB.open('shelfphonic-kept');
					opening.onsuccess = () => {
						const names = ['items', 'parts', 'chunks'];
						const transaction = opening.result.transaction(names, 'readwrite');
						for (const name of names) transaction.objectStore(name).clear();
						transaction.oncomplete = () => resolve(opening.result.close());
					};
				})
		);
		await page.reload();
		await expect(page.getByText('Your browser cleared it')).toBeVisible();
		await page.getByRole('button', { name: 'Dismiss' }).click();

		// Losing the library takes the copy.
		await keep(page, `/book/${alice.id}`);
		await patch({ library_ids: [] });
		await downloads();
		await expect(page.getByText('your account can no longer see it')).toBeVisible();
		await nothing();
		await accessible(page);
		await page.getByRole('button', { name: 'Dismiss' }).click();
		expect(await page.evaluate(async (url) => (await fetch(url)).status, stream)).toBe(404);

		// So does losing the permission to download.
		await patch({ library_ids: [libraries.find((l) => l.name === 'Classics')!.id] });
		await keep(page, `/book/${alice.id}`);
		await patch({ can_download: false });
		await page.reload();
		await downloads();
		await expect(page.getByText('may no longer download files')).toBeVisible();
		await expect.poll(() => stored(page)).toEqual([0, 0, 0]);
		await page.goto(`/book/${alice.id}`);
		await expect(page.getByRole('button', { name: 'Listen', exact: true })).toBeVisible();
		await expect(page.getByRole('button', { name: 'Keep on this device' })).toHaveCount(0);
	});

	test('keeps a podcast episode, on a phone too', async ({ page, context }) => {
		const host = await podcastHost();
		await page.setViewportSize({ width: 360, height: 780 });
		try {
			await ready(page);
			await page.goto('/podcasts');
			await page.getByRole('button', { name: 'Add a podcast' }).click();
			await page.getByLabel('Feed address').fill(host.feed);
			await page.getByRole('button', { name: 'Subscribe' }).click();
			await expect(page.getByRole('heading', { level: 1, name: 'The Night Show' })).toBeVisible();
			const episode = page.getByRole('listitem').filter({ hasText: 'The first night' });
			await episode.getByRole('button', { name: 'Keep on this device' }).click();
			await expect(episode.getByText(kept)).toBeVisible({ timeout: 20_000 });
			await accessible(page);
		} finally {
			// From here on only the copy can be playing.
			host.close();
		}
		await context.setOffline(true);
		await page.goto('/downloads');
		await page.getByRole('button', { name: 'Play The first night' }).click();
		const bar = page.getByRole('region', { name: 'Player' });
		const position = bar.getByLabel('Position');
		const seconds = async () => Number(await position.inputValue()) / 1000;
		await expect.poll(seconds).toBeGreaterThanOrEqual(1);
		await position.fill('30000');
		await expect.poll(seconds).toBeGreaterThanOrEqual(31);
		expect(
			await page.evaluate(
				() => document.documentElement.scrollWidth - document.documentElement.clientWidth
			)
		).toBeLessThanOrEqual(0);
		await accessible(page);
		await bar.getByRole('button', { name: 'More controls' }).click();
		await bar.getByRole('button', { name: 'Close player' }).click();
		await page.getByRole('button', { name: 'Remove all' }).click();
		await page.getByRole('dialog').getByRole('button', { name: 'Remove all' }).click();
		await expect(page.getByText('Nothing is kept here yet.')).toBeVisible();
		await context.setOffline(false);
		await expect.poll(() => stored(page)).toEqual([0, 0, 0]);

		await page.goto('/podcasts');
		await page.getByRole('link', { name: /The Night Show/ }).click();
		await page.getByRole('button', { name: 'Remove podcast' }).click();
		await page.getByRole('dialog').getByRole('button', { name: 'Remove podcast' }).click();
		await expect(page).toHaveURL('/podcasts');
	});
});

test('keeps a library on a WebDAV server', async ({ page }) => {
	// The stand-in that plays the identity provider also serves one folder.
	const address = readFileSync(join(import.meta.dirname, '.issuer'), 'utf8').replace(
		'/idp',
		'/dav'
	);
	await page.setViewportSize({ width: 360, height: 780 });
	await signIn(page, 'admin');
	await page.goto('/settings/libraries');
	// Each library card has a form of its own for another folder, with the same labels.
	const adding = page.locator('section').filter({
		has: page.getByRole('heading', { name: 'Add a library' })
	});
	await adding.getByLabel('Name', { exact: true }).fill('Elsewhere');
	await adding.getByLabel('On a WebDAV server').check();
	await adding.getByLabel('Folder address').fill(address);
	await adding.getByLabel('User name').fill('reader');
	await adding.getByLabel('Password').fill('not it');
	await accessible(page);
	await page.getByRole('button', { name: 'Add and scan' }).click();
	await expect(page.getByRole('alert')).toContainText('refused the user name or password');
	await adding.getByLabel('Password').fill('dav secret');
	await page.getByRole('button', { name: 'Add and scan' }).click();
	await expect(page).toHaveURL('/activity');
	await expect(page.getByText('1 book added.')).toBeVisible({ timeout: 20_000 });

	await page.goto('/settings/libraries');
	const card = page.locator('section').filter({
		has: page.getByRole('heading', { name: 'Elsewhere' })
	});
	await expect(card.getByText(address)).toBeVisible();
	await card.getByRole('button', { name: 'Change sign-in' }).click();
	await card.getByLabel('New user name').fill('reader');
	await accessible(page);
	expect(
		await page.evaluate(
			() => document.documentElement.scrollWidth - document.documentElement.clientWidth
		)
	).toBeLessThanOrEqual(0);
	await card.getByText('Options').click();
	await card.getByRole('button', { name: 'Delete library' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Delete library' }).click();
	await expect(page.getByRole('heading', { name: 'Elsewhere' })).toHaveCount(0);
});

test('adds a free book once an administrator allows it', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/add');
	await expect(page.getByText('No source of free books is on.')).toBeVisible();
	await accessible(page);

	await page.getByRole('link', { name: 'Settings, under Content sources' }).click();
	await page.getByRole('checkbox', { name: 'Project Gutenberg (ebooks)' }).check();
	const folder = page.getByLabel('Folder for added books in Classics');
	await folder.fill(join(media(), '..', 'nowhere'));
	await page.getByRole('button', { name: 'Save the folder for Classics' }).click();
	await expect(page.getByRole('alert')).toContainText("can't open");
	await folder.fill(join(media(), '..', 'added'));
	await page.getByRole('button', { name: 'Save the folder for Classics' }).click();
	await expect(page.getByText('Saved.')).toBeVisible();
	await accessible(page);

	await page.getByRole('link', { name: 'Add books' }).first().click();
	await page.getByLabel('Search Project Gutenberg').fill('austen');
	await page.getByRole('button', { name: 'Search', exact: true }).click();
	const results = page.getByRole('list', { name: 'Results' });
	await expect(results.getByRole('listitem')).toHaveCount(1);
	await accessible(page);
	// By keyboard.
	await results.getByRole('button', { name: 'Add Pride and Prejudice' }).press('Enter');
	const added = page.getByRole('list', { name: 'Added books' });
	await expect(added).toContainText('Added to Classics', { timeout: 30_000 });
	await expect(results).toContainText('In the list below');
	await accessible(page);
	await page.setViewportSize({ width: 375, height: 800 });
	await accessible(page);
	expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);

	// On a phone the way here is from the library.
	await page.goto('/library');
	await page.getByRole('main').getByRole('link', { name: 'Add books' }).click();

	await page.getByRole('button', { name: 'Clear Pride and Prejudice' }).click();
	await expect(added).toBeHidden();
	// The scan that follows a download finds it.
	await expect(async () => {
		await page.goto('/library?q=Pride');
		await expect(page.getByRole('link', { name: /Pride and Prejudice/ })).toBeVisible({
			timeout: 2000
		});
	}).toPass({ timeout: 30_000 });
});

test('looks up many books and applies only what is accepted', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/library');
	await page.getByRole('button', { name: 'Pick books' }).click();
	for (const title of ['Alice', 'Frankenstein', 'The Time Machine']) {
		await page.getByRole('checkbox', { name: `Pick ${title}`, exact: true }).check();
	}
	await expect(page.getByRole('status').filter({ hasText: 'picked' })).toHaveText('3 books picked');
	await accessible(page);
	await page.getByRole('link', { name: 'Look up picked books' }).click();

	await expect(
		page.getByRole('checkbox', { name: 'Use certain matches without asking' })
	).toBeVisible();
	await page.getByRole('button', { name: 'Look up 3 picked books' }).press('Enter');
	await expect(page.getByRole('heading', { name: 'Finished' })).toBeVisible({ timeout: 30_000 });
	await expect(page.getByRole('button', { name: 'To review (3)' })).toBeVisible();
	const books = page.getByRole('list', { name: 'Books' });
	// The stand-in offers another book for all of them, so none is certain.
	await expect(books.getByText('Check this is the same book:')).toHaveCount(3);
	await expect(page.getByRole('button', { name: 'Select certain matches' })).toBeDisabled();

	await books.locator('summary').filter({ hasText: 'Frankenstein' }).click();
	await expect(books.getByRole('checkbox', { name: /^Title/ })).not.toBeChecked();
	await expect(books.getByRole('checkbox', { name: /^Description/ })).toBeChecked();
	await accessible(page);
	await page.setViewportSize({ width: 375, height: 740 });
	const overflow = await page.evaluate(
		() => document.documentElement.scrollWidth - document.documentElement.clientWidth
	);
	expect(overflow).toBeLessThanOrEqual(0);
	await page.setViewportSize({ width: 1280, height: 720 });
	await books.getByRole('button', { name: 'Use chosen details' }).click();
	await expect(page.getByRole('button', { name: 'To review (2)' })).toBeVisible();

	await books.getByRole('button', { name: /^Skip ?Alice$/ }).click();
	await expect(page.getByRole('button', { name: 'To review (1)' })).toBeVisible();
	await books.getByRole('checkbox', { name: 'Select The Time Machine' }).check();
	await page.getByRole('button', { name: 'Accept selected (1)' }).click();
	await expect(page.getByRole('button', { name: 'Updated (2)' })).toBeVisible();
	await expect(page.getByText('Nothing is waiting for you.')).toBeVisible();

	await page.getByRole('button', { name: 'Discard this lookup' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Discard' }).click();
	await expect(page.getByRole('heading', { name: 'Choose books' })).toBeVisible();
});

test('takes requests for books, and lets an administrator answer', async ({ page }) => {
	await signIn(page, 'admin');
	const account = { username: 'asker', password: PASSWORD, role: 'user' };
	const signedIn = await page.request.post('/api/v1/auth/login', {
		data: { username: 'admin', password: PASSWORD, token_delivery: 'body' }
	});
	const { access_token: token } = await signedIn.json();
	const made = await page.request.post('/api/v1/users', {
		headers: { authorization: `Bearer ${token}` },
		data: { ...account, can_download: false, can_edit: false, all_libraries: true }
	});
	expect(made.ok()).toBe(true);
	await page.context().clearCookies();
	await signIn(page, 'asker');

	// From a search that found nothing.
	await page.goto('/library?q=Northanger');
	await page.getByRole('link', { name: 'ask for it' }).click();
	await expect(page.getByLabel('Title')).toHaveValue('Northanger');
	await expect(page.getByText('You have nothing waiting.')).toBeVisible();
	await accessible(page);
	const form = page.getByRole('form', { name: 'Ask for a book' });
	const ask = async (title: string, author: string, format = 'Ebook') => {
		await form.getByLabel('Title').fill(title);
		await form.getByLabel('Author').fill(author);
		await form.getByLabel(format, { exact: true }).check();
		// By keyboard.
		await form.getByLabel('Author').press('Enter');
		await expect(form.getByRole('status')).toContainText(title);
	};
	await ask('Northanger Abbey', 'Jane Austen');
	await ask('Frankenstein', 'Mary Shelley', 'Audiobook');
	await form.getByLabel('Note (optional)').fill('Any edition will do.');
	await ask('Pride and Prejudice', 'Jane Austen');
	const waiting = page.getByRole('list', { name: 'Waiting requests' });
	await expect(waiting.getByRole('listitem')).toHaveCount(3);
	await ask('Sanditon', 'Jane Austen');
	await ask('Sanditon', 'Jane Austen', 'Audiobook');
	await waiting.getByRole('button', { name: 'Withdraw Sanditon' }).first().click();
	await page.getByRole('dialog').getByRole('button', { name: 'Withdraw' }).click();
	await expect(waiting.getByRole('listitem')).toHaveCount(4);
	await accessible(page);

	await page.context().clearCookies();
	await signIn(page, 'admin');
	await page.getByRole('link', { name: 'Requests, 4 waiting' }).click();
	await expect(waiting).toContainText('asked by asker');
	await accessible(page);

	await waiting.getByRole('button', { name: 'Decline Northanger Abbey' }).click();
	await expect(page.getByLabel('Why not?')).toBeFocused();
	await page.getByLabel('Why not?').fill('No free copy to be had.');
	await accessible(page);
	await page.getByRole('button', { name: 'Decline request' }).click();
	await expect(waiting.getByRole('listitem')).toHaveCount(3);
	await expect(page.getByRole('link', { name: 'Requests, 3 waiting' })).toBeVisible();

	await waiting.getByRole('button', { name: 'Mark fulfilled: Frankenstein' }).click();
	const books = page.getByRole('list', { name: 'Books for Frankenstein' });
	await expect(books.getByRole('listitem')).toHaveCount(1);
	await accessible(page);
	await books.getByRole('button', { name: 'Link this book: Frankenstein' }).press('Enter');
	await expect(waiting.getByRole('listitem')).toHaveCount(2);
	const answered = page.getByRole('list', { name: 'Answered requests' });
	await expect(answered.getByRole('link', { name: 'Frankenstein' })).toBeVisible();

	// The source that is on has ebooks, so only an ebook can be looked for there.
	await expect(waiting.getByRole('link', { name: 'Search free sources for Sanditon' })).toHaveCount(
		0
	);
	await waiting.getByRole('link', { name: 'Search free sources for Pride and Prejudice' }).click();
	await expect(page.getByLabel('Search Project Gutenberg')).toHaveValue('Pride and Prejudice');
	await expect(page.getByRole('list', { name: 'Results' })).toContainText('Pride and Prejudice');

	await page.setViewportSize({ width: 320, height: 800 });
	await page.goto('/requests');
	await expect(waiting.getByRole('listitem')).toHaveCount(2);
	await waiting.getByRole('button', { name: 'Mark fulfilled: Sanditon' }).click();
	await expect(page.getByText('No matching audiobook')).toBeVisible();
	await accessible(page);
	expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
	const search = await page.getByRole('searchbox', { name: 'Search your books' }).boundingBox();
	expect(search?.width).toBeGreaterThan(60);
	// By keyboard: the screenshots just taken can still be scrolling the page under a pointer.
	await page.getByRole('button', { name: 'Fulfilled, without a link' }).press('Enter');
	await expect(waiting.getByRole('listitem')).toHaveCount(1);

	await page.context().clearCookies();
	await page.setViewportSize({ width: 1280, height: 720 });
	await signIn(page, 'asker');
	// Told that there are answers, until they have been looked at.
	await page.getByRole('link', { name: 'Requests, 3 answered' }).click();
	await expect(answered).toContainText('Declined: No free copy to be had.');
	await expect(answered.getByText('New', { exact: true })).toHaveCount(3);
	await expect(page.getByRole('link', { name: 'Requests', exact: true })).toBeVisible();
	await accessible(page);
	await page.reload();
	await expect(answered.getByRole('listitem')).toHaveCount(3);
	await expect(answered.getByText('New', { exact: true })).toHaveCount(0);
	await answered.getByRole('button', { name: 'Clear Northanger Abbey' }).click();
	await expect(answered.getByRole('listitem')).toHaveCount(2);
	await accessible(page);
});

/** Alice and a one-second book as numbers one and two of a series, neither yet started. */
async function series(request: APIRequestContext) {
	const answer = await request.post('/api/v1/auth/login', {
		data: { username: 'admin', password: PASSWORD, token_delivery: 'body' }
	});
	const headers = { authorization: `Bearer ${(await answer.json()).access_token}` };
	const get = async (path: string) =>
		(await request.get(`/api/v1${path}`, { headers })).json() as Promise<never>;
	const books: { id: string; edition: string }[] = [];
	for (const title of ['Alice', 'Around the World in Eighty Days']) {
		const found: { items: { id: string; title: string }[] } = await get(
			`/works?q=${encodeURIComponent(title)}`
		);
		const { id } = found.items.find((w) => w.title === title)!;
		const work: { editions: { id: string }[] } = await get(`/works/${id}`);
		books.push({ id, edition: work.editions[0]!.id });
	}
	const [first, second] = books as [(typeof books)[number], (typeof books)[number]];
	const reset = async (name: string) => {
		for (const [index, { id, edition }] of books.entries()) {
			const entry = name ? [{ name, sequence: `${index + 1}` }] : [];
			await request.patch(`/api/v1/works/${id}`, { headers, data: { series: entry } });
			await request.delete(`/api/v1/editions/${edition}/progress`, { headers });
		}
	};
	await reset('Long Journeys');
	return { headers, get, first, second, undo: () => reset('') };
}

test('steps back after a long pause without losing the place', async ({ page, request }) => {
	const books = await series(request);
	await page.clock.install();
	await signIn(page, 'admin');
	await page.goto(`/book/${books.first.id}`);
	await page.getByRole('button', { name: 'Listen', exact: true }).click();
	const bar = page.getByRole('region', { name: 'Player' });
	const position = bar.getByLabel('Position');
	const seconds = async () => Number(await position.inputValue()) / 1000;
	await expect.poll(seconds).toBeGreaterThanOrEqual(1);
	await position.fill('30000');
	await bar.getByRole('button', { name: 'Pause' }).click();

	await page.clock.fastForward('11:00');
	const saved = page.waitForResponse(
		(r) => r.request().method() === 'PUT' && r.url().endsWith('/progress') && r.ok()
	);
	await bar.getByRole('button', { name: 'Play', exact: true }).click();
	await expect.poll(seconds).toBeLessThan(26);
	expect(await seconds()).toBeGreaterThanOrEqual(19);
	await bar.getByRole('button', { name: 'Pause' }).click();
	await saved;
	const kept: { position_ms: number } = await books.get(
		`/editions/${books.first.edition}/progress`
	);
	expect(kept.position_ms).toBeGreaterThanOrEqual(30_000);

	// Switched off, it resumes where it was.
	await bar.getByRole('link', { name: 'Play queue' }).click();
	await page.getByRole('checkbox', { name: /Step back after a pause/ }).uncheck();
	await position.fill('30000');
	await bar.getByRole('button', { name: 'Play', exact: true }).click();
	await bar.getByRole('button', { name: 'Pause' }).click();
	await page.clock.fastForward('11:00');
	await bar.getByRole('button', { name: 'Play', exact: true }).click();
	// Read at once: a step back would show as some twenty seconds.
	expect(await seconds()).toBeGreaterThanOrEqual(30);
	await page.getByRole('checkbox', { name: /Step back after a pause/ }).check();
	await bar.getByRole('button', { name: 'Close player' }).click();
	await books.undo();
});

test('carries on with a series, and puts the queue first', async ({ page, request }) => {
	const books = await series(request);
	const host = await podcastHost();
	try {
		await signIn(page, 'admin');
		await page.goto(`/book/${books.first.id}`);
		await page.getByRole('button', { name: 'Listen', exact: true }).click();
		const bar = page.getByRole('region', { name: 'Player' });
		const position = bar.getByLabel('Position');
		const seconds = async () => Number(await position.inputValue()) / 1000;
		const finishAlice = async () => {
			await expect.poll(seconds).toBeGreaterThanOrEqual(1);
			await position.fill('80000');
		};

		// Announced first, and it can be refused.
		await finishAlice();
		await expect(bar.getByText('Next, from Long Journeys, number 2')).toBeVisible();
		await accessible(page);
		await bar.getByRole('button', { name: "Don't play" }).click();
		await expect(bar.getByText(/^Next, from/)).toBeHidden();
		await page.getByRole('button', { name: 'Listen again' }).click();
		await finishAlice();
		await bar.getByRole('button', { name: 'Play now' }).click();
		await expect(bar).toContainText('Around the World');
		await bar.getByRole('button', { name: 'Close player' }).click();

		// An episode and a book, put in the queue and reordered.
		await page.goto('/podcasts');
		await page.getByRole('button', { name: 'Add a podcast' }).click();
		await page.getByLabel('Feed address').fill(host.feed);
		await page.getByRole('button', { name: 'Subscribe' }).click();
		await expect(page.getByRole('heading', { level: 1, name: 'The Night Show' })).toBeVisible();
		const episode = page.getByRole('listitem').filter({ hasText: 'The first night' });
		await page.goto(`/book/${books.second.id}`);
		await page.getByRole('button', { name: 'Add to queue' }).click();
		await expect(page.getByRole('button', { name: 'Remove from queue' })).toBeVisible();
		await page.goto('/podcasts');
		await page.getByRole('link', { name: /The Night Show/ }).click();
		await episode.getByRole('button', { name: 'Add to queue' }).click();

		await page
			.getByRole('navigation', { name: 'Main' })
			.getByRole('link', { name: /^Play queue/ })
			.click();
		const waiting = page.getByRole('list', { name: 'Waiting' }).getByRole('listitem');
		await expect(waiting).toHaveText([/Around the World/, /The first night/]);
		await page.getByRole('button', { name: 'Move The first night up' }).press('Enter');
		await expect(waiting).toHaveText([/The first night/, /Around the World/]);
		await expect(page.getByRole('button', { name: 'Move The first night down' })).toBeFocused();
		await page.reload();
		await expect(waiting).toHaveText([/The first night/, /Around the World/]);
		await accessible(page);
		await page.setViewportSize({ width: 320, height: 800 });
		expect(
			await page.evaluate(
				() => document.documentElement.scrollWidth - document.documentElement.clientWidth
			)
		).toBeLessThanOrEqual(0);
		await accessible(page);
		await page.setViewportSize({ width: 1280, height: 720 });

		// The queue plays through, ahead of the series, with no announcement to wait for.
		await page.goto(`/book/${books.first.id}`);
		await page.getByRole('button', { name: /^(Listen|Continue)/ }).click();
		await finishAlice();
		await expect(bar).toContainText('The first night', { timeout: 10_000 });
		await expect.poll(seconds).toBeGreaterThanOrEqual(1);
		await page.setViewportSize({ width: 320, height: 800 });
		await bar.getByRole('button', { name: 'More controls' }).click();
		await expect(bar.getByRole('link', { name: 'Play queue, 1 waiting' })).toBeVisible();
		expect(
			await page.evaluate(
				() => document.documentElement.scrollWidth - document.documentElement.clientWidth
			)
		).toBeLessThanOrEqual(0);
		await accessible(page);
		await page.setViewportSize({ width: 1280, height: 720 });
		// To the episode's very end, however long the browser finds it.
		await position.press('End');
		await expect(bar).toContainText('Around the World', { timeout: 10_000 });
		await expect(bar.getByRole('link', { name: 'Play queue', exact: true })).toBeVisible();
		await bar.getByRole('button', { name: 'Close player' }).click();

		await page.goto('/podcasts');
		await page.getByRole('link', { name: /The Night Show/ }).click();
		await page.getByRole('button', { name: 'Remove podcast' }).click();
		await page.getByRole('dialog').getByRole('button', { name: 'Remove podcast' }).click();
		await expect(page).toHaveURL('/podcasts');
	} finally {
		host.close();
		await books.undo();
	}
});

test('suggests from your own books, and lets you arrange the home page', async ({
	page,
	request
}) => {
	const books = await series(request);
	try {
		await request.put(`/api/v1/editions/${books.first.edition}/progress`, {
			headers: books.headers,
			data: { position_ms: 80_000, finished: true }
		});
		await signIn(page, 'admin');
		const next = page.getByRole('list', { name: 'Next in your series' });
		await expect(next).toContainText('Around the World');
		await expect(next).toContainText('Book 2 of Long Journeys, after Alice');
		await expect(
			page
				.getByRole('list', { name: 'Favourite authors' })
				.getByRole('link', { name: /Lewis Carroll/ })
		).toBeVisible();
		await accessible(page);

		const headings = page.getByRole('main').getByRole('heading', { level: 2 });
		await page.getByRole('button', { name: 'Arrange' }).click();
		const up = page.getByRole('button', { name: 'Move Next in your series up' });
		for (let i = 0; i < 3; i++) await up.press('Enter');
		await expect(up).toBeFocused();
		await page.getByRole('checkbox', { name: 'Show Your collection' }).uncheck();
		await page.setViewportSize({ width: 320, height: 800 });
		expect(await sideways(page)).toBeLessThanOrEqual(0);
		await accessible(page);
		await page.getByRole('button', { name: 'Save' }).click();
		await expect(page.getByRole('button', { name: 'Arrange' })).toBeFocused();
		await expect(headings.first()).toHaveText('Next in your series');
		await expect(page.getByRole('heading', { name: 'Your collection' })).toHaveCount(0);

		// Kept with the account, not the browser.
		await page.reload();
		await expect(headings.first()).toHaveText('Next in your series');
		await expect(page.getByRole('heading', { name: 'Your collection' })).toHaveCount(0);
		expect(await sideways(page)).toBeLessThanOrEqual(0);

		await page.getByRole('button', { name: 'Arrange' }).click();
		await page.getByRole('button', { name: 'Use the usual layout' }).click();
		await expect(page.getByRole('heading', { name: 'Your collection' })).toBeVisible();

		// A shared genre makes one book worth suggesting, until it is turned down.
		const shared: { items: { id: string }[] } = await books.get('/works?q=Dracula');
		const other = shared.items[0]!.id;
		const tag = async (genres: string[]) => {
			for (const id of [books.first.id, other]) {
				await request.patch(`/api/v1/works/${id}`, { headers: books.headers, data: { genres } });
			}
		};
		await tag(['Curious']);
		try {
			await page.reload();
			const suggested = page.getByRole('list', { name: 'Recommended for you' });
			const decline = suggested.getByRole('button', { name: 'Not interested in Dracula' });
			await decline.click();
			await expect(page.getByRole('status').filter({ hasText: 'suggested' })).toContainText(
				'Dracula'
			);
			const undo = page.getByRole('button', { name: 'Undo' });
			await expect(undo).toBeFocused();
			await expect(decline).toHaveCount(0);
			await accessible(page);
			await undo.press('Enter');
			await expect(decline).toBeVisible();

			// Turned down again, and taken back later from where the page is arranged.
			await decline.click();
			await expect(decline).toHaveCount(0);
			await page.reload();
			await expect(decline).toHaveCount(0);
			await page.getByRole('button', { name: 'Arrange' }).click();
			await page.setViewportSize({ width: 320, height: 800 });
			const again = page.getByRole('button', { name: 'Suggest again: Dracula' });
			await expect(again).toBeVisible();
			expect(await sideways(page)).toBeLessThanOrEqual(0);
			await accessible(page);
			await again.click();
			await expect(decline).toBeVisible();
			await page.setViewportSize({ width: 1280, height: 720 });
		} finally {
			await tag([]);
		}
	} finally {
		await request.delete('/api/v1/home/layout', { headers: books.headers });
		await books.undo();
	}
});

/** A mail server on this machine that takes everything and keeps it. */
async function mailServer() {
	const letters: { to: string; data: string }[] = [];
	const server = createTcpServer((socket) => {
		let pending = '';
		let to = '';
		let data: string[] | undefined;
		const answer = (line: string) => socket.write(`${line}\r\n`);
		socket.setEncoding('latin1');
		socket.on('error', () => {});
		socket.on('data', (chunk: string) => {
			const lines = (pending + chunk).split('\r\n');
			pending = lines.pop()!;
			for (const line of lines) {
				if (data) {
					if (line !== '.') data.push(line.replace(/^\./, ''));
					else {
						letters.push({ to, data: data.join('\r\n') });
						data = undefined;
						answer('250 queued');
					}
				} else if (/^EHLO/i.test(line)) answer('250 stand-in');
				// An address that doesn't exist.
				else if (/^RCPT TO:<nobody@/i.test(line)) answer('550 5.1.1 no such user');
				else if (/^RCPT TO:/i.test(line)) {
					to = /<(.*)>/.exec(line)![1]!;
					answer('250 ok');
				} else if (/^DATA$/i.test(line)) {
					data = [];
					answer('354 go on');
				} else if (/^QUIT/i.test(line)) socket.end('221 bye\r\n');
				else answer('250 ok');
			}
		});
		answer('220 stand-in ready');
	});
	await new Promise<void>((ready) => server.listen(0, '127.0.0.1', ready));
	const { port } = server.address() as { port: number };
	/** The newest letter to an address, its quoted-printable undone, once it has this in it. */
	const letter = async (address: string, containing: string) => {
		const found = () =>
			letters
				.filter((l) => l.to === address)
				.map((l) => l.data.replaceAll('=\r\n', '').replaceAll('=3D', '='))
				.findLast((text) => text.includes(containing));
		await expect.poll(found, { timeout: 20_000 }).toBeTruthy();
		return found()!;
	};
	return { port, letter, close: () => server.close() };
}

test('sends email: a test, books to an e-reader, and a forgotten password', async ({ page }) => {
	const mail = await mailServer();
	const signedIn = await page.request.post('/api/v1/auth/login', {
		data: { username: 'admin', password: PASSWORD, token_delivery: 'body' }
	});
	const headers = { authorization: `Bearer ${(await signedIn.json()).access_token}` };
	let person: string | undefined;
	const narrow = async () => {
		await page.setViewportSize({ width: 320, height: 800 });
		expect(await sideways(page)).toBeLessThanOrEqual(0);
		await accessible(page);
		await page.setViewportSize({ width: 1280, height: 800 });
	};

	try {
		await page.context().clearCookies();
		await signIn(page, 'admin');
		await page.goto('/settings/mail');
		await accessible(page);
		await page.getByLabel('Server', { exact: true }).fill('127.0.0.1');
		await page.getByLabel('Security', { exact: true }).selectOption('none');
		await page.getByLabel('Port', { exact: true }).fill(String(mail.port));
		await page.getByLabel("Sender's address").fill('books@example.com');
		await page.getByRole('button', { name: 'Save', exact: true }).click();
		await expect(page.getByRole('status')).toContainText('Saved.');
		await page.getByLabel('Send a test message to').fill('someone@example.com');
		await page.getByRole('button', { name: 'Send test' }).click();
		await expect(page.getByText('The mail server accepted the message.')).toBeVisible();
		await mail.letter('someone@example.com', 'Shelfphonic');
		await narrow();

		// Nothing is scheduled on this server, so the page says what is missing and offers no form.
		await page.goto('/settings/backups');
		await expect(page.getByText('Nothing can be sent yet.')).toBeVisible();
		await expect(page.getByRole('button', { name: 'Save' })).toHaveCount(0);
		await narrow();

		const made = await page.request.post('/api/v1/users', {
			headers,
			data: {
				username: 'forgetful',
				password: PASSWORD,
				role: 'user',
				can_download: true,
				can_edit: false,
				all_libraries: true
			}
		});
		expect(made.ok()).toBe(true);
		person = (await made.json()).id;
		await page.context().clearCookies();
		await signIn(page, 'forgetful');

		await page.goto('/settings/email');
		await accessible(page);
		// A mistyped address is refused by the mail server, which the person is told.
		await page.getByLabel('Email address', { exact: true }).fill('nobody@example.com');
		await page.getByLabel('Your password').first().fill(PASSWORD);
		await page.getByRole('button', { name: 'Send a code' }).click();
		await expect(page.getByText('A code is on its way to that address.')).toBeVisible();
		await expect(async () => {
			await page.reload();
			const returned = page.getByRole('list', { name: 'Your addresses that bounced' });
			await expect(returned).toContainText('nobody@example.com', { timeout: 1000 });
		}).toPass();
		await narrow();

		// An administrator sees it too, and can clear it.
		await page.context().clearCookies();
		await signIn(page, 'admin');
		await page.goto('/settings/mail');
		const bounced = page.getByRole('list', { name: 'Addresses that bounced' });
		await expect(bounced).toContainText('5.1.1');
		await narrow();
		await page.getByRole('button', { name: 'Clear nobody@example.com' }).click();
		await expect(page.getByText('nobody@example.com is cleared.')).toBeVisible();
		await expect(bounced).toHaveCount(0);
		await page.context().clearCookies();
		await signIn(page, 'forgetful');

		await page.goto('/settings/email');
		await page.getByLabel('Email address', { exact: true }).fill('forgetful@example.com');
		await page.getByLabel('Your password').first().fill(PASSWORD);
		await page.getByRole('button', { name: 'Send a code' }).click();
		const confirmation = await mail.letter('forgetful@example.com', 'within an hour:');
		const code = confirmation.split('within an hour:')[1]!.trim().split(/\s/)[0]!;
		await page.getByLabel('Code from the email').fill(code);
		await page.getByRole('button', { name: 'Confirm', exact: true }).click();
		await expect(page.getByText('Your address is confirmed.')).toBeVisible();
		await page.getByLabel('A book I asked for is answered').check();
		await page.getByRole('button', { name: 'Save', exact: true }).click();
		await expect(page.getByText('Saved.')).toBeVisible();

		await page.getByLabel('Device name').fill('Kindle');
		await page.getByLabel("Device's email address").fill('reader_1@kindle.com');
		await page.getByRole('button', { name: 'Add e-reader' }).click();
		await expect(page.getByRole('list', { name: 'Your e-readers' })).toContainText('Kindle');
		await narrow();

		await page.goto('/library?q=Emma');
		await page.getByRole('link', { name: /Emma/ }).first().click();
		await page.getByRole('button', { name: 'Send to Kindle' }).click();
		await expect(page.getByText('Queued for Kindle.')).toBeVisible();
		await narrow();
		await mail.letter('reader_1@kindle.com', 'filename="Emma.pdf"');
		await page.goto('/settings/email');
		await expect(page.getByRole('list', { name: 'Sent books' })).toContainText(
			'Accepted by the mail server'
		);
		await narrow();

		await page.getByLabel('Send my email in').selectOption('es');
		await page.getByRole('button', { name: 'Save language' }).click();
		await expect(page.getByRole('status').filter({ hasText: 'Saved.' })).toBeVisible();
		await narrow();

		await page.context().clearCookies();
		await page.goto('/login');
		await page.getByRole('link', { name: 'Forgot your password?' }).click();
		await accessible(page);
		await page.getByLabel('Username or email address').fill('forgetful');
		await page.getByRole('button', { name: 'Send a link' }).click();
		await expect(page.getByRole('status')).toContainText('a link is on its way');
		await narrow();

		const reset = await mail.letter('forgetful@example.com', '/reset-password#');
		expect(reset).toContain('Se ha pedido una');
		const address = `http://localhost:${process.env.E2E_PORT ?? '14284'}/reset-password`;
		const link = new RegExp(`${address}#\\S+`).exec(reset)![0];
		await page.goto(link);
		await expect(page).toHaveURL(address);
		await narrow();
		const changed = 'another horse entirely';
		await page.getByLabel('New password', { exact: true }).fill(changed);
		await page.getByLabel('New password again').fill(changed);
		await page.getByRole('button', { name: 'Set password' }).click();
		await expect(page.getByRole('status')).toContainText('Your password has been changed');

		// A link works once.
		await page.goto('about:blank');
		await page.goto(link);
		await page.getByLabel('New password', { exact: true }).fill(changed);
		await page.getByLabel('New password again').fill(changed);
		await page.getByRole('button', { name: 'Set password' }).click();
		await expect(page.getByRole('alert')).toBeVisible();

		await page.goto('/login');
		await page.getByLabel('Username').fill('forgetful');
		await page.getByLabel('Password', { exact: true }).fill(changed);
		await page.getByRole('button', { name: 'Sign in' }).click();
		await expect(page.getByRole('navigation', { name: 'Main' })).toBeVisible();
	} finally {
		if (person) await page.request.delete(`/api/v1/users/${person}`, { headers });
		await page.request.delete('/api/v1/email', { headers });
		mail.close();
	}
});

// Last, because it changes a book's chapters and track order.
test('edits chapters and track order, and makes one file from the tracks', async ({ page }) => {
	await signIn(page, 'admin');
	await page.goto('/library?q=Alice');
	await page.getByRole('link', { name: /Alice/ }).click();
	await page.getByRole('link', { name: 'Audiobook tools' }).click();
	await expect(page.getByRole('heading', { level: 1, name: 'Audiobook tools' })).toBeVisible();
	await expect(page.getByText('Nothing looks wrong.')).toBeVisible();
	await accessible(page);

	const first = page.getByRole('group', { name: 'Chapter 1' });
	await first.getByLabel('Name of chapter 1').fill('Down the hole');
	await first.getByLabel('Starts').fill('soon');
	await page.getByRole('button', { name: 'Save chapters' }).click();
	await expect(page.getByRole('alert')).toContainText("can't be read");
	await first.getByLabel('Starts').fill('0:00');
	await page.getByRole('button', { name: 'Save chapters' }).click();
	await expect(page.getByText('Chapters saved.')).toBeVisible();
	await expect(page.getByText('scans leave them alone')).toBeVisible();

	// By keyboard.
	await page.getByRole('button', { name: 'Move 2.mp3 up' }).press('Enter');
	await page.getByRole('button', { name: 'Save order' }).click();
	await expect(page.getByText('Track order saved.')).toBeVisible();
	await expect(page.getByLabel('Name of chapter 1')).toHaveValue('The Pool of Tears');
	await expect(page.getByLabel('Name of chapter 2')).toHaveValue('Down the hole');

	await page.getByLabel('Even out the loudness').check();
	await page.getByRole('button', { name: 'Combine into one M4B' }).click();
	const download = page.getByRole('link', { name: 'Download Alice.m4b' });
	await expect(download).toBeVisible({ timeout: 30_000 });
	const saved = page.waitForEvent('download');
	await download.click();
	expect((await saved).suggestedFilename()).toBe('Alice.m4b');

	await page.setViewportSize({ width: 320, height: 800 });
	expect(await sideways(page)).toBeLessThanOrEqual(0);
	await accessible(page);

	// An administrator sees what was made across all books.
	const tools = page.url();
	await page.goto('/settings/made-files');
	await expect(page.getByText('Alice.m4b')).toBeVisible();
	await expect(page.getByText(/in 1 folder/)).toBeVisible();
	expect(await sideways(page)).toBeLessThanOrEqual(0);
	await accessible(page);
	await page.goto(tools);

	await page.getByRole('button', { name: 'Delete these files: Combine into one M4B' }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Delete', exact: true }).click();
	await expect(download).toBeHidden();
	await page.goto('/settings/made-files');
	await expect(page.getByText(/in 0 folders/)).toBeVisible();
	await page.goto(tools);

	// Both edits can be given back to the files.
	const restore = async (section: string) => {
		const area = page.getByRole('region', { name: section });
		await area.getByRole('button', { name: 'Restore from the files' }).click();
		await page.getByRole('dialog').getByRole('button', { name: 'Restore', exact: true }).click();
	};
	await restore('Track order');
	await expect(page.getByLabel('Name of chapter 1')).toHaveValue('Down the hole', {
		timeout: 20_000
	});
	await restore('Chapters');
	await expect(page.getByLabel('Name of chapter 1')).toHaveValue('The Rabbit-Hole', {
		timeout: 20_000
	});
});
