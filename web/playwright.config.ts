import { defineConfig, devices } from '@playwright/test';

// Another port where something else holds the usual one. The full suite expects the usual one.
const port = process.env.E2E_PORT ?? '14284';

export default defineConfig({
	testDir: 'tests',
	workers: 1,
	timeout: 60_000,
	forbidOnly: Boolean(process.env.CI),
	reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
	use: {
		...devices['Desktop Chrome'],
		baseURL: `http://127.0.0.1:${port}`,
		actionTimeout: 8_000,
		trace: 'retain-on-failure'
	},
	webServer: {
		command: 'node tests/server.mjs',
		url: `http://127.0.0.1:${port}/health/ready`,
		reuseExistingServer: false,
		timeout: 60_000
	}
});
