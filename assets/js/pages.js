// SPDX-License-Identifier: MIT OR Apache-2.0

// The canvas of a page (plan 5.4). Each grid of the canvas — the page's and
// that of every container, tab and section — is a list the vendored
// Sortable lets components be dragged in and between; the handle at the
// right edge of a component makes it wider or narrower by whole columns.
// Every drop and every resize is sent at once, and the answer is the
// canvas as the server has it now: this script holds nothing and has no
// text for people.

function send(canvas, address, values) {
  window.htmx.ajax('PATCH', address, { source: canvas, target: '#nx-canvas', swap: 'outerHTML', values });
}

function sortable(canvas) {
  if (!window.Sortable) return;
  for (const grid of canvas.querySelectorAll('.nx-page-grid')) {
    if (grid.dataset.sorted) continue;
    grid.dataset.sorted = '1';
    window.Sortable.create(grid, {
      group: 'nx-page',
      handle: '.nx-drag',
      draggable: '.nx-cell',
      animation: 120,
      // Pointer events rather than the browser's drag and drop: the same
      // with a mouse, a pen and a finger.
      forceFallback: true,
      onEnd(e) {
        if (e.from === e.to && e.oldIndex === e.newIndex) return;
        send(canvas, canvas.dataset.place.replace('{id}', e.item.dataset.id), {
          parent: e.to.dataset.parent ?? '',
          slot: e.to.dataset.slot ?? '0',
          index: String(e.newIndex),
        });
      },
    });
  }
}

// Resizing: the width follows the pointer in whole columns of the grid the
// component stands in, and is saved when the pointer is let go.
// Listened for on the document, so that a canvas swapped in needs nothing.
function resizable() {
  document.addEventListener('pointerdown', (e) => {
    const handle = e.target.closest?.('#nx-canvas .nx-resize');
    if (!handle) return;
    const canvas = handle.closest('#nx-canvas');
    const columns = Number(canvas.dataset.columns) || 12;
    const cell = handle.closest('.nx-cell');
    const grid = cell?.parentElement;
    if (!cell || !grid) return;
    e.preventDefault();
    handle.setPointerCapture(e.pointerId);
    const left = cell.getBoundingClientRect().left;
    const column = grid.getBoundingClientRect().width / columns;
    const before = Number(cell.dataset.width);
    let width = before;
    const set = (w) => {
      cell.classList.remove(`nx-w-${width}`);
      width = w;
      cell.classList.add(`nx-w-${width}`);
    };
    const move = (m) => set(Math.max(1, Math.min(columns, Math.round((m.clientX - left) / column))));
    const up = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', up);
      if (width !== before) send(canvas, canvas.dataset.width.replace('{id}', cell.dataset.id), { width: String(width) });
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', up);
  });
}

function start() {
  const canvas = document.getElementById('nx-canvas');
  if (canvas) sortable(canvas);
}

resizable();

document.body.addEventListener('htmx:afterSettle', start);
// Sortable is loaded with `defer`, this module after it.
start();
