// Starts the real server with an empty data folder and a few generated books.
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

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
