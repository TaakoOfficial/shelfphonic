import { createHmac } from 'node:crypto';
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
	await expect.poll(seconds).toBeGreaterThanOrEqual(41);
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
	await expect.poll(async () => Number(await position.inputValue())).toBeGreaterThanOrEqual(60_000);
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

	await page.route('**/converted*', (route) => route.fulfill(unreadable));
	await page.goBack();
	await page.goBack();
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
		expect((await pageOf())[1]).toBeGreaterThan(3);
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

	await page.getByRole('button', { name: 'Sign out', exact: true }).click();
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
