/** How this device plays. Both are on until switched off. */
class Preferences {
	/** Carry on with the next book of a series. */
	series = $state(localStorage.getItem('continue-series') !== 'off');
	/** Step back a little after a pause. */
	rewind = $state(localStorage.getItem('smart-rewind') !== 'off');

	setSeries(on: boolean) {
		this.series = on;
		localStorage.setItem('continue-series', on ? 'on' : 'off');
	}

	setRewind(on: boolean) {
		this.rewind = on;
		localStorage.setItem('smart-rewind', on ? 'on' : 'off');
	}
}

export const preferences = new Preferences();
