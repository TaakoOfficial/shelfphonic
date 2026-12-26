// A book with media overlays, read aloud. Stands on its own, so that it can run by itself as
// well as after the rest.
import AxeBuilder from '@axe-core/playwright';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const PASSWORD = 'correct horse battery';

/** A server with its administrator and the narrated book, however it was left. */
async function prepared(request: APIRequestContext) {
	const account = { username: 'admin', password: PASSWORD };
	const status = await (await request.get('/api/v1/setup')).json();
	if (status.needs_setup) await request.post('/api/v1/setup', { data: account });
	const session = await (
		await request.post('/api/v1/auth/login', { data: { ...account, token_delivery: 'body' } })
	).json();
	const headers = { authorization: `Bearer ${session.access_token}` };
	const media = readFileSync(join(import.meta.dirname, '.media-path'), 'utf8');
	await request.post('/api/v1/libraries', {
		headers,
		data: { name: 'Aloud', paths: [join(media, '..', 'aloud')] }
	});
	const found = async () =>
		(await (await request.get('/api/v1/works?q=Aloud', { headers })).json()).items[0];
	await expect.poll(async () => !!(await found())).toBe(true);
	const work = await (await request.get(`/api/v1/works/${(await found()).id}`, { headers })).json();
	const edition = work.editions[0].id as string;
	// Each test starts at the beginning.
	await request.delete(`/api/v1/editions/${edition}/reading`, { headers });
	const place = async () =>
		(await (await request.get(`/api/v1/editions/${edition}/reading`, { headers })).json())
			?.location as string | undefined;
	return { address: `/book/${work.id}/read/${edition}`, place };
}

async function signIn(page: Page) {
	await page.goto('/login');
	await page.getByLabel('Username').fill('admin');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByRole('navigation', { name: 'Main' })).toBeVisible();
}

const holder = (page: Page) => page.locator('iframe[title="Text of the book"]');
const text = (page: Page) => page.frameLocator('iframe[title="Text of the book"]');
/** What is highlighted as being read. */
const spoken = (page: Page) => text(page).locator('[data-narrated]');
const bar = (page: Page) => page.getByRole('region', { name: 'Read along' });
const sentences = (page: Page) =>
	bar(page).getByRole('slider', { name: 'Sentence in this section' });
const button = (page: Page, name: string) => bar(page).getByRole('button', { name, exact: true });
/** The page shown, of those the chapter is cut into. */
const pageNumber = async (page: Page) =>
	Number((await holder(page).getAttribute('data-page'))?.split('/')[0]);

async function accessible(page: Page) {
	for (const theme of ['dark', 'light']) {
		await page.evaluate((t) => (document.documentElement.dataset.theme = t), theme);
		await page.screenshot({ path: test.info().outputPath(`readalong-${theme}.png`) });
		const { violations } = await new AxeBuilder({ page }).analyze();
		expect(violations.map((v) => [v.id, v.nodes.map((n) => n.target)])).toEqual([]);
	}
}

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

test('reads a book aloud, following it across pages and chapters', async ({ page, request }) => {
	const book = await prepared(request);
	await signIn(page);
	await page.goto(book.address);
	await expect(text(page).getByRole('heading', { name: 'Told' })).toBeVisible();

	await page.getByRole('button', { name: 'Read along' }).click();
	await expect(sentences(page)).toHaveAttribute('aria-valuetext', 'Sentence 1 of 12');
	await expect(spoken(page)).toHaveCount(0);
	await button(page, 'Play').click();
	await expect(spoken(page)).toHaveText('First sentence number 1.');
	await expect(spoken(page)).toHaveAttribute('aria-current', 'true');
	await accessible(page);
	// The voice moves on by itself, over the silence between.
	await expect(spoken(page)).toHaveText('First sentence number 2.', { timeout: 15_000 });
	await button(page, 'Pause').click();
	await expect(button(page, 'Play')).toBeVisible();

	// Jumping far turns to the page the sentence is on.
	expect(await pageNumber(page)).toBe(1);
	await sentences(page).fill('8');
	await expect(spoken(page)).toHaveText('First sentence number 9.');
	await expect(spoken(page)).toBeInViewport();
	await expect.poll(() => pageNumber(page)).toBeGreaterThan(1);

	// The place is kept, and playing goes on from it after coming back.
	await expect.poll(book.place).toMatch(/^0:[1-9]/);
	await page.reload();
	await expect(text(page).getByText('First sentence number 9.')).toBeInViewport();
	await page.getByRole('button', { name: 'Read along' }).click();
	await button(page, 'Play').click();
	await expect(spoken(page)).toHaveText('First sentence number 9.');

	// Faster, and on through the end of the chapter, past the one without narration.
	await bar(page).getByRole('combobox', { name: 'Speed' }).selectOption('3');
	await sentences(page).fill('11');
	await expect(text(page).getByRole('heading', { name: 'Told again' })).toBeVisible({
		timeout: 15_000
	});
	await expect(spoken(page)).toHaveText(/Last sentence number/);
	await expect(bar(page).getByRole('status')).toHaveText('End of the narration.', {
		timeout: 15_000
	});
	await expect(button(page, 'Play')).toBeVisible();
	await expect.poll(book.place).toMatch(/^2:/);

	await button(page, 'Stop reading along').click();
	await expect(bar(page)).toHaveCount(0);
	await expect(spoken(page)).toHaveCount(0);
});

test('plays from a sentence, by pointer and by keyboard', async ({ page, request }) => {
	const book = await prepared(request);
	await signIn(page);
	await page.goto(book.address);
	await page.getByRole('button', { name: 'Read along' }).click();

	// Pressing a sentence, even near the edge of the page, plays it and turns nothing.
	const second = text(page).getByText('First sentence number 2.');
	await expect(second).toHaveAttribute('data-clip', 's2');
	await second.click();
	await expect(spoken(page)).toHaveText('First sentence number 2.');
	await expect(button(page, 'Pause')).toBeVisible();
	expect(await pageNumber(page)).toBe(1);

	// The controls answer to the keyboard.
	await button(page, 'Pause').focus();
	await page.keyboard.press('Space');
	await expect(button(page, 'Play')).toBeFocused();
	await button(page, 'Next sentence').focus();
	await page.keyboard.press('Enter');
	await expect(spoken(page)).toHaveText('First sentence number 3.');
	await sentences(page).focus();
	await page.keyboard.press('ArrowRight');
	await expect(spoken(page)).toHaveText('First sentence number 4.');

	// Turning away by hand stops the page following; the voice goes on.
	await button(page, 'Play').click();
	await page.getByRole('button', { name: 'Next page' }).click();
	await page.getByRole('button', { name: 'Next page' }).click();
	const away = await pageNumber(page);
	await expect(sentences(page)).toHaveAttribute('aria-valuetext', 'Sentence 5 of 12', {
		timeout: 15_000
	});
	expect(await pageNumber(page)).toBe(away);
	await button(page, 'Back to the narration').click();
	await expect(spoken(page)).toBeInViewport();
	await expect(button(page, 'Back to the narration')).toHaveCount(0);

	// Paused and elsewhere, play starts from what is on screen.
	await button(page, 'Pause').click();
	// The keys that move through the book, from outside its controls.
	await page.getByRole('heading', { name: 'Aloud' }).click();
	await page.keyboard.press('End');
	await button(page, 'Play').click();
	await expect(spoken(page)).toHaveText(/Last sentence number/);
});

test('follows while scrolling', async ({ page, request }) => {
	const book = await prepared(request);
	await signIn(page);
	await page.evaluate(() => localStorage.setItem('reader', JSON.stringify({ flow: 'scroll' })));
	await page.goto(book.address);
	await expect(text(page).getByRole('heading', { name: 'Told', exact: true })).toBeVisible();
	await page.getByRole('button', { name: 'Read along' }).click();
	await button(page, 'Play').click();
	await expect(spoken(page)).toHaveText('First sentence number 1.');
	await sentences(page).fill('9');
	await expect(spoken(page)).toHaveText('First sentence number 10.');
	await expect(spoken(page)).toBeInViewport();
	await expect(button(page, 'Back to the narration')).toHaveCount(0);

	// On a narrow phone every control is still on the screen.
	await page.setViewportSize({ width: 320, height: 640 });
	for (const name of ['Previous sentence', 'Pause', 'Next sentence', 'Stop reading along']) {
		await expect(button(page, name)).toBeInViewport({ ratio: 1 });
	}
	await expect(sentences(page)).toBeInViewport({ ratio: 1 });
	await expect(spoken(page)).toBeInViewport();
});
