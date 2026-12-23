// Starts the real server with an empty data folder and a few generated books.
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { crc32 } from 'node:zlib';

const root = mkdtempSync(join(tmpdir(), 'shelfphonic-e2e-'));
const media = join(root, 'media');

/** @param {string} file @param {Record<string, string>} tags @param {string} [art] @param {number} [seconds] */
function audiobook(file, tags, art, seconds = 1) {
	const path = join(media, file);
	mkdirSync(dirname(path), { recursive: true });
	const metadata = Object.entries(tags).flatMap(([k, v]) => ['-metadata', `${k}=${v}`]);
	const picture = art
		? [
				'-f',
				'lavfi',
				'-i',
				`color=${art}:s=500x500`,
				'-map',
				'0',
				'-map',
				'1',
				'-frames:v',
				'1',
				'-c:v',
				'mjpeg',
				'-disposition:v',
				'attached_pic'
			]
		: [];
	execFileSync('ffmpeg', [
		'-v',
		'error',
		'-nostdin',
		'-f',
		'lavfi',
		'-i',
		`sine=duration=${seconds}`,
		...picture,
		...metadata,
		'-b:a',
		'32k',
		path
	]);
}
// Long enough to play, and in a format every browser knows.
for (const [track, title] of ['The Rabbit-Hole', 'The Pool of Tears'].entries()) {
	const tags = { album: 'Alice', artist: 'Lewis Carroll', title, track: `${track + 1}` };
	audiobook(`Lewis Carroll/Alice/${track + 1}.mp3`, tags, undefined, 40);
}
audiobook(
	'Mary Shelley/Frankenstein.m4b',
	{
		album: 'Frankenstein',
		artist: 'Mary Shelley',
		composer: 'Dan Stevens',
		date: '1818',
		genre: 'Gothic'
	},
	'0x5b7a8c'
);
audiobook(
	'H. G. Wells/The Time Machine/The Time Machine.mp3',
	{
		album: 'The Time Machine',
		artist: 'H. G. Wells',
		series: 'Scientific Romances',
		'series-part': '1'
	},
	'0xa8763e'
);
audiobook('Jules Verne/Around the World in Eighty Days.m4b', {
	album: 'Around the World in Eighty Days',
	artist: 'Jules Verne'
});
/** @type {[string, string][]} */
const pdfs = [
	['Jane Austen', 'Emma'],
	['Bram Stoker', 'Dracula'],
	['Emily Brontë', 'Wuthering Heights']
];
for (const [author, title] of pdfs) {
	const path = join(media, author, `${title}.pdf`);
	mkdirSync(dirname(path), { recursive: true });
	writeFileSync(path, `%PDF-1.4 ${title}`);
}
writeFileSync(join(import.meta.dirname, '.media-path'), media);

/** An Audiobookshelf backup: a ZIP file, here without compression, around a database. */
function backup() {
	const path = join(root, 'absdatabase.sqlite');
	const db = new DatabaseSync(path);
	const all = JSON.stringify({ download: true, accessAllLibraries: true, accessAllTags: true });
	const mark = JSON.stringify([{ libraryItemId: 'i1', time: 5, title: 'Down the hole' }]);
	const at = "'2024-05-05 10:00:00.000 +00:00'";
	db.exec(`
		CREATE TABLE users (id, username, pash, type, isActive, isLocked, permissions, bookmarks, createdAt);
		CREATE TABLE libraries (id, name, displayOrder, mediaType);
		CREATE TABLE libraryFolders (id, path, libraryId);
		CREATE TABLE books (id, title, isbn, asin, explicit, duration, audioFiles);
		CREATE TABLE authors (id, name);
		CREATE TABLE bookAuthors (bookId, authorId);
		CREATE TABLE libraryItems (id, relPath, mediaId, mediaType, libraryId, libraryFolderId);
		CREATE TABLE mediaProgresses (mediaItemId, mediaItemType, currentTime, isFinished, ebookProgress,
			finishedAt, createdAt, updatedAt, userId);
		CREATE TABLE devices (id, deviceId, clientName, clientVersion, deviceName, deviceVersion, extraData);
		CREATE TABLE playbackSessions (id, mediaItemId, mediaItemType, mediaPlayer, startTime, currentTime,
			timeListening, date, createdAt, updatedAt, userId, deviceId);
		CREATE TABLE collections (id, name, description, createdAt);
		CREATE TABLE collectionBooks (collectionId, bookId, "order");
		CREATE TABLE playlists (id, name, description, createdAt, userId);
		CREATE TABLE playlistMediaItems (playlistId, mediaItemId, mediaItemType, "order");
		INSERT INTO users VALUES ('r', 'root', NULL, 'root', 1, 0, '${all}', '${mark}', ${at}),
			('l', 'listener', NULL, 'user', 1, 0, '${all}', '[]', ${at}),
			('g', 'guest', NULL, 'guest', 1, 0, '${all}', '[]', ${at});
		INSERT INTO libraries VALUES ('lib', 'Books', 1, 'book');
		INSERT INTO libraryFolders VALUES ('f', '/audiobooks', 'lib');
		INSERT INTO books VALUES ('b1', 'Alice', NULL, NULL, 0, 80, '[{}]'),
			('b2', 'The Time Machine', NULL, NULL, 0, 1, '[{}]'), ('b3', 'Lost', NULL, NULL, 0, 9, '[{}]');
		INSERT INTO libraryItems VALUES ('i1', 'Lewis Carroll/Alice', 'b1', 'book', 'lib', 'f'),
			('i2', 'H. G. Wells/The Time Machine', 'b2', 'book', 'lib', 'f'),
			('i3', 'Nobody/Lost', 'b3', 'book', 'lib', 'f');
		INSERT INTO mediaProgresses VALUES ('b1', 'book', 50, 0, 0, NULL, ${at}, ${at}, 'r'),
			('b3', 'book', 5, 0, 0, NULL, ${at}, ${at}, 'l');
	`);
	db.close();
	const data = readFileSync(path);
	const name = Buffer.from('absdatabase.sqlite');
	/** @param {number} signature @param {number} extra @param {boolean} central */
	const header = (signature, extra, central) => {
		const out = Buffer.alloc(extra);
		let at = out.writeUInt32LE(signature);
		if (central) at = out.writeUInt16LE(20, at);
		at = out.writeUInt16LE(20, at) + 8; // No flags, no compression, no date.
		at = out.writeUInt32LE(crc32(data), at);
		at = out.writeUInt32LE(data.length, at);
		at = out.writeUInt32LE(data.length, at);
		out.writeUInt16LE(name.length, at);
		return Buffer.concat([out, name]);
	};
	const local = header(0x04034b50, 30, false);
	const central = header(0x02014b50, 46, true);
	const end = Buffer.alloc(22);
	end.writeUInt32LE(0x06054b50);
	end.writeUInt16LE(1, 8);
	end.writeUInt16LE(1, 10);
	end.writeUInt32LE(central.length, 12);
	end.writeUInt32LE(local.length + data.length, 16);
	return Buffer.concat([local, data, central, end]);
}
writeFileSync(join(import.meta.dirname, '.backup.audiobookshelf'), backup());

const binary = resolve(import.meta.dirname, '../../target/debug/shelfphonic');
const server = spawn(binary, [], {
	stdio: 'inherit',
	env: {
		...process.env,
		SHELFPHONIC_DATA_DIR: join(root, 'data'),
		SHELFPHONIC_LISTEN: '127.0.0.1:14284'
	}
});
const stop = () => server.kill();
process.on('SIGTERM', stop);
process.on('SIGINT', stop);
server.on('exit', (code) => {
	rmSync(root, { recursive: true, force: true });
	process.exit(code ?? 0);
});
