// SPDX-License-Identifier: MIT OR Apache-2.0

// The signature pad of a signature field in the form of a record (plan 5.1).
//
// Drawing on the canvas with a mouse, a pen or a finger makes lines. When a
// line ends, the picture is sent as a PNG, as the body of a request, to the
// address in `data-upload` — the same as a file field's upload — and the
// number of the stored document is put into the hidden control of the
// field. Saving the form is what puts the signature into the record.
// "Clear" empties the canvas and the hidden control.
//
// It holds no data and no text for people: the picture is on the canvas
// and the number in the form; messages are the server's, or the general one
// in `data-msg-failed`.

function csrf() {
  try { return JSON.parse(document.body.getAttribute('hx-headers') || '{}')['x-csrf-token'] || ''; }
  catch { return ''; }
}

function say(pad, text) {
  const place = pad.querySelector('.nx-file-message');
  if (place) place.textContent = text;
}

// The pixels of the canvas follow its size on the screen, so that lines are sharp.
function fit(canvas) {
  const ratio = window.devicePixelRatio || 1;
  const box = canvas.getBoundingClientRect();
  const width = Math.max(1, Math.round(box.width * ratio));
  const height = Math.max(1, Math.round(box.height * ratio));
  if (canvas.width === width && canvas.height === height) return;
  canvas.width = width;
  canvas.height = height;
  const pen = canvas.getContext('2d');
  pen.scale(ratio, ratio);
  pen.lineWidth = 2;
  pen.lineCap = 'round';
  pen.lineJoin = 'round';
  pen.strokeStyle = '#111';
}

async function send(pad, canvas) {
  const blob = await new Promise((done) => canvas.toBlob(done, 'image/png'));
  if (!blob) return;
  let status = 0, html = '';
  try {
    const res = await fetch(pad.dataset.upload + '?name=signature.png', {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream', 'X-CSRF-Token': csrf(), 'HX-Request': 'true' },
      body: blob,
    });
    status = res.status;
    html = await res.text();
  } catch { /* network error: status stays 0 */ }
  const t = document.createElement('template');
  t.innerHTML = html;
  const link = status === 201 ? t.content.querySelector('[data-doc]') : null;
  if (link) {
    pad.querySelector('input[type=hidden]').value = link.dataset.doc;
    say(pad, '');
  } else {
    say(pad, t.content.textContent.trim() || pad.dataset.msgFailed || '');
  }
}

function start(pad) {
  if (pad.dataset.ready) return;
  pad.dataset.ready = '1';
  const canvas = pad.querySelector('canvas');
  let drawing = false;
  let last = null;
  const at = (event) => {
    const box = canvas.getBoundingClientRect();
    return { x: event.clientX - box.left, y: event.clientY - box.top };
  };
  canvas.addEventListener('pointerdown', (event) => {
    fit(canvas);
    drawing = true;
    last = at(event);
    canvas.setPointerCapture(event.pointerId);
    // The picture the record holds is replaced by what is drawn now.
    pad.querySelector('.nx-signature-held')?.remove();
    event.preventDefault();
  });
  canvas.addEventListener('pointermove', (event) => {
    if (!drawing) return;
    const now = at(event);
    const pen = canvas.getContext('2d');
    pen.beginPath();
    pen.moveTo(last.x, last.y);
    pen.lineTo(now.x, now.y);
    pen.stroke();
    last = now;
  });
  const end = () => {
    if (!drawing) return;
    drawing = false;
    send(pad, canvas);
  };
  canvas.addEventListener('pointerup', end);
  canvas.addEventListener('pointercancel', end);
}

document.addEventListener('pointerover', (event) => {
  const pad = event.target instanceof Element ? event.target.closest('.nx-signature') : null;
  if (pad) start(pad);
});

document.addEventListener('click', (event) => {
  const target = event.target instanceof Element ? event.target : null;
  if (!target || !target.closest('[data-signature-clear]')) return;
  const pad = target.closest('.nx-signature');
  if (!pad) return;
  const canvas = pad.querySelector('canvas');
  canvas.getContext('2d').clearRect(0, 0, canvas.width, canvas.height);
  pad.querySelector('.nx-signature-held')?.remove();
  pad.querySelector('input[type=hidden]').value = '';
  say(pad, '');
});
