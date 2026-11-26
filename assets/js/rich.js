// SPDX-License-Identifier: MIT OR Apache-2.0

// The editor of a rich text field in the record form (plan 3.4). The form
// sends a text area with the HTML; this script puts an editable area and a
// row of buttons beside it, hides the text area and writes the area's HTML
// into it as it changes. The browser's own editing commands do the work.
// The server cleans whatever arrives (no50kyear-core::rich): this script
// holds no data and decides nothing.

function sync(area, source) {
  source.value = area.textContent.trim() === '' && !area.querySelector('li') ? '' : area.innerHTML;
}

function arm(root) {
  for (const editor of root.querySelectorAll('.nx-rich[hidden]')) {
    const source = editor.parentElement.querySelector(`textarea.nx-rich-source[name="${CSS.escape(editor.dataset.for)}"]`);
    const area = editor.querySelector('.nx-rich-area');
    if (!source || !area) continue;
    editor.hidden = false;
    source.hidden = true;
    // A hidden control cannot be pointed at by the browser's own check;
    // the server says what is missing.
    if (source.required) { source.required = false; area.setAttribute('aria-required', 'true'); }
    area.addEventListener('input', () => sync(area, source));
    area.addEventListener('blur', () => sync(area, source));
    for (const button of editor.querySelectorAll('.nx-rich-tools button[data-cmd]')) {
      // Pressing a button must not take the selection from the text.
      button.addEventListener('mousedown', (e) => e.preventDefault());
      button.addEventListener('click', () => {
        area.focus();
        const cmd = button.dataset.cmd;
        if (['h2', 'h3', 'p', 'blockquote'].includes(cmd)) {
          document.execCommand('formatBlock', false, cmd);
        } else if (cmd === 'createLink') {
          const url = editor.querySelector('.nx-rich-url')?.value.trim();
          document.execCommand(url ? 'createLink' : 'unlink', false, url || undefined);
        } else {
          document.execCommand(cmd, false);
        }
        sync(area, source);
      });
    }
  }
}

try { document.execCommand('defaultParagraphSeparator', false, 'p'); } catch { /* not every browser */ }
document.body.addEventListener('htmx:afterSettle', (e) => arm(e.target));
arm(document);
