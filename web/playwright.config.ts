import { defineConfig, devices } from '@playwright/test';

export default defineConfig({
	testDir: 'tests',
	workers: 1,
	timeout: 60_000,
	forbidOnly: Boolean(process.env.CI),
	reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
	use: {
		...devices['Desktop Chrome'],
		baseURL: 'http://127.0.0.1:14284',
		actionTimeout: 8_000,
		trace: 'retain-on-failure'
	},
	webServer: {
		command: 'node tests/server.mjs',
		url: 'http://127.0.0.1:14284/health/ready',
		reuseExistingServer: false,
		timeout: 60_000
	}
});
