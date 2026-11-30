// SPDX-License-Identifier: MIT OR Apache-2.0

// The upload of the documents area (plan 7.4): the files chosen in an
// `<input type="file" data-nx-documents=…>` are sent one by one to the
// upload of the workspace (`POST /w/{ws}/files`, as a file field does) and
// then filed in the folder (`POST …/documents/files`); the folder is shown
// again when all are in. Nothing is kept here; texts come from the page.

function csrf() {
  try {
    return JSON.parse(document.body.getAttribute('hx-headers') || '{}')['x-csrf-token'] || '';
  } catch {
    return '';
  }
}

function say(text) {
  const messages = document.getElementById('nx-messages');
  if (!messages) return;
  const p = document.createElement('p');
  p.className = 'nx-message-error';
  p.setAttribute('role', 'alert');
  p.textContent = text;
  messages.append(p);
}

async function send(control, file) {
  const stored = await fetch(`${control.dataset.upload}?name=${encodeURIComponent(file.name)}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/octet-stream', 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
    body: file,
  });
  if (stored.status !== 201) throw new Error(`${file.name}: ${stored.status}`);
  const box = document.createElement('template');
  box.innerHTML = await stored.text();
  const id = box.content.querySelector('[data-doc]')?.dataset.doc;
  if (!id) throw new Error(file.name);
  const filed = await fetch(`${control.dataset.nxDocuments}/files`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded', 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
    body: new URLSearchParams({ document: id, folder: control.dataset.folder }),
  });
  if (!filed.ok) throw new Error(`${file.name}: ${filed.status}`);
}

document.addEventListener('change', async (event) => {
  const control = event.target.closest?.('input[type="file"][data-nx-documents]');
  if (!control) return;
  control.disabled = true;
  for (const file of control.files) {
    try {
      await send(control, file);
    } catch (error) {
      say(`${control.dataset.failed || ''} ${error.message}`.trim());
    }
  }
  location.reload();
});
