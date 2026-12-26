import type { Plugin } from '#lib/api/client.ts';

/** What granting each permission means, in words. */
const permissions: Record<Plugin['permissions'][number], string> = {
	'metadata.search':
		'Be sent the title and author someone types when looking up a book’s details, and offer details and covers',
	'metadata.match_many':
		'Be sent the titles and first authors of many books at once, when an editor looks them up together',
	'storage.read':
		'Hold the files of a library: list them and send their contents, which this server reads and plays',
	'content.search':
		'Be sent searches of its books, and offer files that are added to a library when someone asks',
	'events.books.added': 'Be told of new books: titles, authors and the library’s name',
	'events.scan.finished': 'Be told when a scan of a library ends, with its counts',
	'events.request.created': 'Be told of books asked for: title and author, not who asked',
	'events.request.answered': 'Be told how a request for a book was answered, not to whom',
	'events.backup.failed': 'Be told that a scheduled backup failed',
	'libraries.read': 'Be sent the names of your libraries when it runs',
	'libraries.scan': 'Ask for a library to be scanned, at most once in ten minutes each',
	'podcasts.refresh': 'Ask for every podcast feed to be read again, at most once an hour',
	'backups.create': 'Ask for the database to be backed up on this server, at most once a day',
	'catalog.read':
		'Be sent the titles, authors, series, years and formats of every book, when you export',
	'files.import': 'Be sent a file you choose, to read the list of books in it'
};

export const permissionText = (permission: Plugin['permissions'][number]) =>
	permissions[permission];

const kinds: Record<Plugin['kinds'][number], string> = {
	metadata: 'Details of books',
	content: 'Source of books',
	notifications: 'Notifications',
	automation: 'Automation',
	export: 'Export',
	import: 'Import',
	storage: 'Storage for libraries'
};

export const kindText = (kind: Plugin['kinds'][number]) => kinds[kind];

export const statusText: Record<Plugin['status'], string> = {
	pending: 'Waiting for approval',
	on: 'On',
	off: 'Off',
	needs_settings: 'Needs settings',
	incompatible: 'Not compatible with this server'
};
