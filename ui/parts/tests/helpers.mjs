// Shared by the tests. They run on the compiled files in ui/dist/, so `npm run build` comes first.
import { readFileSync } from 'node:fs';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

export const ui = new URL('../../', import.meta.url);
export const read = (path) => readFileSync(new URL(path, ui), 'utf8');
export const sampleJson = () => JSON.parse(read('parts/reference/sample-board.json'));

export const boardModule = await import(new URL('dist/board/index.js', ui).href);
export const parts = await import(new URL('dist/parts/src/index.js', ui).href);

export const board = boardModule.readBoard(sampleJson());
export const asOf = board.repository.as_of;
export const tasks = boardModule.taskViews(board);
export const deliveries = boardModule.deliveryViews(board);
export const task = (id) => tasks.find((t) => t.id === id);

/** The markup of one part. */
export const html = (part, props, ...children) => renderToStaticMarkup(createElement(part, props, ...children));
