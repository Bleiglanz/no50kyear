// SPDX-License-Identifier: MIT OR Apache-2.0

// Conditions of a record form (plan 5.3). A control of the form can be
// shown only where a condition holds (`data-visible-if`) and changed only
// where another holds (`data-editable-if`). Each condition is one test of
// one control of the same form: its name, the test, the value as the
// control holds it, and how to compare (`number`, `iso`, `text`). This
// script decides them while the form is filled in, as a help; the server
// decides again when the form is saved, and its word counts.
//
// It holds no data: everything is read from the form as it is now.

function current(form, name) {
  const all = [...form.elements].filter((el) => el.name === name);
  const values = [];
  for (const el of all) {
    if ((el.type === 'checkbox' || el.type === 'radio') && !el.checked) continue;
    if (el.type === 'hidden' && all.length > 1) continue;
    if (el instanceof HTMLSelectElement && el.multiple) {
      for (const o of el.selectedOptions) values.push(o.value);
      continue;
    }
    values.push(el.value);
  }
  return values.join('; ').trim();
}

function number(text, decimal) {
  const plain = decimal === ','
    ? text.replace(/[\s.]/g, '').replace(',', '.')
    : text.replace(/[\s,]/g, '');
  const n = Number(plain);
  return text.trim() === '' || Number.isNaN(n) ? null : n;
}

function holds(form, condition) {
  const have = current(form, condition.c);
  const want = condition.v;
  if (condition.t === 'is_empty') return have === '';
  if (condition.t === 'not_empty') return have !== '';
  if (have === '') return condition.t === 'ne' && want !== '';
  if (condition.t === 'contains') return have.toLowerCase().includes(want.toLowerCase());
  let a = have, b = want;
  if (condition.k === 'number') {
    a = number(have, condition.d);
    b = number(want, condition.d);
    if (a === null || b === null) return false;
  } else if (condition.k === 'text') {
    a = a.toLowerCase();
    b = b.toLowerCase();
  }
  switch (condition.t) {
    case 'eq': return a === b;
    case 'ne': return a !== b;
    case 'lt': return a < b;
    case 'le': return a <= b;
    case 'gt': return a > b;
    case 'ge': return a >= b;
    default: return true;
  }
}

function parse(text) {
  try { return text ? JSON.parse(text) : null; } catch { return null; }
}

function decide(form) {
  for (const box of form.querySelectorAll('.nx-cond')) {
    const visible = parse(box.dataset.visibleIf);
    const editable = parse(box.dataset.editableIf);
    if (visible) box.hidden = !holds(form, visible);
    if (editable) {
      const locked = !holds(form, editable);
      for (const el of box.querySelectorAll('input, select, textarea, button')) {
        if (el.type === 'hidden') continue;
        el.disabled = locked;
      }
      box.toggleAttribute('data-locked', locked);
    }
  }
}

function decideAll() {
  for (const form of document.querySelectorAll('form')) {
    if (form.querySelector('.nx-cond')) decide(form);
  }
}

document.addEventListener('input', (event) => {
  const form = event.target instanceof Element ? event.target.closest('form') : null;
  if (form && form.querySelector('.nx-cond')) decide(form);
});
document.addEventListener('change', (event) => {
  const form = event.target instanceof Element ? event.target.closest('form') : null;
  if (form && form.querySelector('.nx-cond')) decide(form);
});
document.body.addEventListener('htmx:afterSettle', decideAll);
window.addEventListener('load', decideAll);
decideAll();
