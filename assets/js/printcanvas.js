// SPDX-License-Identifier: MIT OR Apache-2.0

// The canvas of a print layout's part (plan 7.7). A placed block is dragged
// to another spot, or resized by its corner, on the grid of the layout;
// what changes are the numbers of its controls in the designer's form
// (`b.placed.<n>.x`, `.y`, `.width`, `.height`), which the preview and
// "save" send as they would typed ones. This script holds nothing and has
// no text for people.

function input(n, name) {
  return document.querySelector(`#nx-print-layout [name="b.placed.${n}.${name}"]`);
}

function snap(mm, grid) {
  return Math.round(mm / grid) * grid;
}

document.addEventListener('pointerdown', (e) => {
  const box = e.target.closest?.('.nx-print-placed');
  if (!box || e.button !== 0) return;
  const canvas = box.closest('.nx-print-canvas');
  const n = box.dataset.placed;
  const scale = Number(canvas.dataset.scale);
  const grid = Number(canvas.dataset.grid) || 1;
  const area = { width: Number(canvas.dataset.width), height: Number(canvas.dataset.height) };
  const resizing = e.target.classList.contains('nx-print-resize');
  const fields = { x: input(n, 'x'), y: input(n, 'y'), width: input(n, 'width'), height: input(n, 'height') };
  if (!fields.x || !fields.y || !fields.width || !fields.height) return;
  const from = {
    x: Number(fields.x.value) || 0,
    y: Number(fields.y.value) || 0,
    width: Number(fields.width.value) || 5,
    // Without a height: as high as the box is drawn.
    height: Number(fields.height.value) || Math.round(box.offsetHeight / scale),
  };
  const start = { x: e.clientX, y: e.clientY };
  e.preventDefault();
  box.setPointerCapture(e.pointerId);
  box.classList.add('nx-print-moving');
  const follow = (m) => {
    const dx = (m.clientX - start.x) / scale;
    const dy = (m.clientY - start.y) / scale;
    if (resizing) {
      const width = Math.min(Math.max(5, snap(from.width + dx, grid)), area.width - from.x);
      const height = Math.min(Math.max(3, snap(from.height + dy, grid)), area.height - from.y);
      fields.width.value = String(width);
      fields.height.value = String(height);
      box.style.width = `${width * scale}px`;
      box.style.height = `${height * scale}px`;
    } else {
      const x = Math.min(Math.max(0, snap(from.x + dx, grid)), Math.max(0, area.width - from.width));
      const y = Math.min(Math.max(0, snap(from.y + dy, grid)), Math.max(0, area.height - from.height));
      fields.x.value = String(x);
      fields.y.value = String(y);
      box.style.left = `${x * scale}px`;
      box.style.top = `${y * scale}px`;
    }
  };
  const up = () => {
    box.removeEventListener('pointermove', follow);
    box.removeEventListener('pointerup', up);
    box.removeEventListener('pointercancel', up);
    box.classList.remove('nx-print-moving');
  };
  box.addEventListener('pointermove', follow);
  box.addEventListener('pointerup', up);
  box.addEventListener('pointercancel', up);
});

// A number typed into the controls moves the box as well.
document.addEventListener('input', (e) => {
  const m = /^b\.placed\.(\d+)\.(x|y|width|height)$/.exec(e.target.name || '');
  if (!m) return;
  const box = document.querySelector(`.nx-print-placed[data-placed="${m[1]}"]`);
  if (!box) return;
  const scale = Number(box.closest('.nx-print-canvas').dataset.scale);
  const value = Number(e.target.value) || 0;
  const style = { x: 'left', y: 'top', width: 'width', height: 'height' }[m[2]];
  box.style[style] = value || m[2] !== 'height' ? `${value * scale}px` : '';
});
