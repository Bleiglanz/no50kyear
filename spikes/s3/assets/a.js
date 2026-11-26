// Variant A: click-to-edit. The server renders the editor and the saved row;
// this script only opens cells and carries Tab / Enter to the next cell.
let next = null; // { id, f } to open after the running save

const cellOf = (p) => document.querySelector(`#r${p.id} > td[data-f="${p.f}"]`);
const posOf = (td) => td && td.dataset.f && { id: td.parentElement.dataset.id, f: td.dataset.f };

function open(td) {
  if (!td || td.classList.contains('editing')) return;
  htmx.ajax('GET', `/a/cell/${td.parentElement.dataset.id}/${td.dataset.f}`, { target: td, swap: 'outerHTML' });
}

document.addEventListener('click', (e) => {
  const td = e.target.closest('#grid tbody td[data-f]');
  if (!td || e.target.closest('button')) return;
  // An open editor saves on blur and replaces its row; open the clicked cell after that.
  if (document.querySelector('#grid td.editing')) next = posOf(td);
  else open(td);
});

document.addEventListener('keydown', (e) => {
  const input = e.target.closest?.('#grid input.ed');
  if (!input) return;
  const td = input.parentElement, tr = td.parentElement;
  if (e.key === 'Escape') {
    input.dataset.cancel = '1';
    htmx.ajax('GET', `/a/row/${tr.dataset.id}`, { target: tr, swap: 'outerHTML' });
  } else if (e.key === 'Enter') {
    const below = tr.nextElementSibling;
    next = below?.dataset.id ? { id: below.dataset.id, f: td.dataset.f } : null;
    input.blur();
  } else if (e.key === 'Tab') {
    e.preventDefault();
    const side = e.shiftKey ? td.previousElementSibling : td.nextElementSibling;
    const row = e.shiftKey ? tr.previousElementSibling : tr.nextElementSibling;
    next = posOf(side) || posOf(e.shiftKey ? row?.lastElementChild : row?.firstElementChild);
    input.blur();
  }
});

document.addEventListener('htmx:beforeRequest', (e) => {
  if (e.detail.elt.dataset?.cancel) e.preventDefault();
});

document.addEventListener('htmx:afterSettle', () => {
  const input = document.querySelector('#grid input.ed:not([data-seen])');
  if (input) {
    input.dataset.seen = '1';
    input.focus();
    input.select();
    next = null; // a new editor: either the one asked for, or a rejected save
    return;
  }
  // A failed save keeps its editor or shows a conflict: stay there.
  if (next && !document.querySelector('#grid td.editing, #grid td.conflict')) open(cellOf(next));
  next = null;
});
