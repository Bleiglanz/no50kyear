// SPDX-License-Identifier: MIT OR Apache-2.0

// The upload control of a file field in the form of a record.
//
// Choosing a file sends it at once, as the body of a request, to the
// address in `data-upload`. The answer is a link to the stored file with
// the number of its document in `data-doc`; the link is shown and the
// number put into the hidden control of the field. Saving the form is what
// puts the file into the record. "Remove" empties the hidden control.
//
// A control with `data-many` holds several files: each chosen file is
// added, each shown file has a button that takes it out again, and the
// hidden control holds the numbers of those shown, in their order, joined
// by `data-sep`.
//
// It holds no data and no text for people: what is shown is what the
// server answered, or the general message in `data-msg-failed`; the
// numbers are read from what is shown.

function csrf() {
  try { return JSON.parse(document.body.getAttribute('hx-headers') || '{}')['x-csrf-token'] || ''; }
  catch { return ''; }
}

function say(control, text) {
  const place = control.querySelector('.nx-file-message');
  if (place) place.textContent = text;
}

// The hidden control of a control for several files says what is shown.
function recount(control) {
  const ids = [...control.querySelectorAll('.nx-file-shown [data-item]')].map((item) => item.dataset.item);
  control.querySelector('input[type=hidden]').value = ids.join(control.dataset.sep || '; ');
}

function show(control, link) {
  const shown = control.querySelector('.nx-file-shown');
  if (!('many' in control.dataset)) {
    control.querySelector('input[type=hidden]').value = link.dataset.doc;
    shown.replaceChildren(link);
    return;
  }
  // The same file twice is one file.
  if (shown.querySelector('[data-item="' + CSS.escape(link.dataset.doc) + '"]')) return;
  const item = document.createElement('span');
  item.className = 'nx-file-item';
  item.dataset.item = link.dataset.doc;
  item.append(link);
  const drop = control.querySelector('template');
  if (drop) item.append(drop.content.cloneNode(true));
  shown.append(item);
  recount(control);
}

async function send(control, file) {
  let status = 0, html = '';
  try {
    const res = await fetch(control.dataset.upload + '?name=' + encodeURIComponent(file.name), {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream', 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
      body: file,
    });
    status = res.status;
    html = await res.text();
  } catch { /* network error: status stays 0 */ }
  const t = document.createElement('template');
  t.innerHTML = html;
  const link = status === 201 ? t.content.querySelector('[data-doc]') : null;
  if (link) show(control, link);
  else say(control, t.content.textContent.trim() || control.dataset.msgFailed || '');
}

async function upload(control, input) {
  const files = [...(input.files || [])];
  if (!files.length) return;
  say(control, '');
  control.setAttribute('aria-busy', 'true');
  // One after the other: they are shown in the order they were chosen.
  for (const file of files) await send(control, file);
  control.removeAttribute('aria-busy');
  // The same file can be chosen again after a failure.
  input.value = '';
}

// Delegated: the form of a record comes and goes with the panel.
document.addEventListener('change', (event) => {
  const input = event.target;
  if (!(input instanceof HTMLInputElement) || input.type !== 'file') return;
  const control = input.closest('.nx-file-control');
  if (control) upload(control, input);
});

document.addEventListener('click', (event) => {
  const target = event.target instanceof Element ? event.target : null;
  const control = target && target.closest('.nx-file-control');
  if (!control) return;
  const drop = target.closest('[data-file-drop]');
  if (drop) {
    drop.closest('[data-item]')?.remove();
    recount(control);
    say(control, '');
    return;
  }
  if (target.closest('[data-file-clear]')) {
    control.querySelector('input[type=hidden]').value = '';
    control.querySelector('.nx-file-shown').replaceChildren();
    say(control, '');
  }
});
