// SPDX-License-Identifier: MIT OR Apache-2.0

// The logo of an organization's branding (plan 7.8): the chosen picture is
// read here and put into the form's field `logo_data` as base64, which the
// server decodes and checks (PNG, JPEG or WebP, 200 KB). This script holds
// nothing and has no text for people.

document.addEventListener('change', (e) => {
  const input = e.target;
  if (!input.matches?.('#nx-branding input.nx-branding-file')) return;
  const field = input.form.querySelector('input[name="logo_data"]');
  const file = input.files?.[0];
  if (!field) return;
  if (!file) {
    field.value = '';
    return;
  }
  const reader = new FileReader();
  reader.addEventListener('load', () => {
    const url = String(reader.result);
    field.value = url.slice(url.indexOf(',') + 1);
  });
  reader.readAsDataURL(file);
});
