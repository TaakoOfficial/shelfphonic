// Runs before the first paint, so the page never flashes the wrong theme.
(() => {
	let choice = null;
	try {
		choice = localStorage.getItem('theme');
	} catch {
		/* storage is blocked; follow the system */
	}
	const light = choice ? choice === 'light' : matchMedia('(prefers-color-scheme: light)').matches;
	document.documentElement.dataset.theme = light ? 'light' : 'dark';
})();
