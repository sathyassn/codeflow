// Shared by the tests. They run on the compiled files in ui/dist/, so `npm run build` comes first.
import { readFileSync } from 'node:fs';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

export const ui = new URL('../../', import.meta.url);
export const read = (path) => readFileSync(new URL(path, ui), 'utf8');
export const sampleJson = () => JSON.parse(read('parts/reference/sample-board.json'));

export const boardModule = await import(new URL('dist/board/index.js', ui).href);
export const parts = await import(new URL('dist/parts/src/index.js', ui).href);

/** The time of the read: six minutes after the sample was written. A board that is read without it, and without a verdict, backs no state. */
export const NOW = '2026-12-25T18:00:00Z';
/** Reads a board as a page does: with the time of the read. */
export const readNow = (json, options = {}) => boardModule.readBoard(json, { now: NOW, ...options });
/** The verdict of a caller that a document of Agent Fleet is current. */
export const CURRENT = { age: { current: true, asOf: '2027-01-07T09:10:00Z' } };

export const board = readNow(sampleJson());
export const asOf = board.repository.as_of;
export const tasks = boardModule.taskViews(board);
export const deliveries = boardModule.deliveryViews(board);
export const task = (id) => tasks.find((t) => t.id === id);

/** The markup of one part. */
export const html = (part, props, ...children) => renderToStaticMarkup(createElement(part, props, ...children));
