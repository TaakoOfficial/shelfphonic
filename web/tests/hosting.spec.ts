import AxeBuilder from '@axe-core/playwright';
import { expect, test, type APIRequestContext, type Page } from '@playwright/test';

// What the host sets through the management API, as the people using the server see it.

const PASSWORD = 'correct horse battery';
const operator = { authorization: 'Bearer e2e-management-token-0123456789abcdef' };
// One pixel.
const LOGO = Buffer.from(
	'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
	'base64'
);
const unbranded = { name: null, accent_color: null, support_url: null };

async function manage(
	request: APIRequestContext,
	method: 'put' | 'post' | 'delete',
	path: string,
	data?: object
) {
	const response = await request[method](`/management/v1${path}`, { headers: operator, data });
	expect(response.ok(), await response.text()).toBe(true);
}

async function accessible(page: Page) {
	for (const theme of ['dark', 'light']) {
		await page.evaluate((t) => (document.documentElement.dataset.theme = t), theme);
		const { violations } = await new AxeBuilder({ page }).analyze();
		expect(violations.map((v) => [v.id, v.nodes.map((n) => n.target)])).toEqual([]);
	}
}

async function signIn(page: Page) {
	await page.goto('/login');
	await page.getByLabel('Username').fill('admin');
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByRole('navigation', { name: 'Main' })).toBeVisible();
}

// The other tests share this server, so it is put back as it was.
test.afterAll(async ({ request }) => {
	await manage(request, 'post', '/reactivate');
	await manage(request, 'put', '/limits', {});
	await manage(request, 'put', '/branding', unbranded);
	await manage(request, 'delete', '/branding/logo');
});

test('a hosted server carries its host’s name, limits and suspension', async ({
	page,
	request
}) => {
	const status = await (await request.get('/api/v1/setup')).json();
	if (status.needs_setup) {
		const made = await request.post('/api/v1/setup', {
			data: { username: 'admin', password: PASSWORD }
		});
		expect(made.ok()).toBe(true);
	}

	await manage(request, 'put', '/branding', {
		name: 'Corner Books',
		accent_color: '#102060',
		support_url: 'https://support.example.test/'
	});
	const logo = await request.put('/management/v1/branding/logo', {
		headers: { ...operator, 'content-type': 'application/octet-stream' },
		data: LOGO
	});
	expect(logo.ok(), await logo.text()).toBe(true);

	await page.goto('/login');
	await expect(page).toHaveTitle('Sign in – Corner Books');
	await expect(page.getByText('Corner Books', { exact: true })).toBeVisible();
	await expect(page.getByText('Your stories. Your server.')).toHaveCount(0);
	await expect(page.locator('img[src^="/api/v1/instance/logo"]')).toBeVisible();
	// A colour too dark for the dark theme is lightened there, and kept where it reads.
	await accessible(page);

	await signIn(page);
	await expect(page.getByRole('link', { name: 'Corner Books home' })).toBeVisible();

	await manage(request, 'put', '/limits', { max_users: 30, max_conversions: 0 });
	await page.goto('/activity/server');
	const plan = page.getByRole('region', { name: 'Plan limits' });
	await expect(plan).toContainText('of 30');
	await expect(plan).toContainText('Set by whoever hosts this server.');
	await expect(plan.getByRole('textbox')).toHaveCount(0);
	await expect(plan.getByRole('button')).toHaveCount(0);
	await accessible(page);

	// Anything already sent this month is more than a byte.
	await manage(request, 'put', '/limits', { monthly_transfer_bytes: 1 });
	await page.getByRole('link', { name: 'Settings' }).click();
	await expect(page.getByText("This month's transfer allowance is used up")).toBeVisible();
	await manage(request, 'put', '/limits', {});

	await manage(request, 'post', '/suspend', { message: 'Payment is overdue.' });
	await page.goto('/');
	await expect(page.getByRole('heading', { name: 'This server is suspended' })).toBeVisible();
	await expect(page.getByText('Payment is overdue.')).toBeVisible();
	await expect(page.getByRole('link', { name: 'Contact support' })).toHaveAttribute(
		'href',
		'https://support.example.test/'
	);
	await accessible(page);

	await manage(request, 'post', '/reactivate');
	await page.getByRole('button', { name: 'Try again' }).click();
	await expect(page.getByRole('navigation', { name: 'Main' }).first()).toBeVisible();
});
