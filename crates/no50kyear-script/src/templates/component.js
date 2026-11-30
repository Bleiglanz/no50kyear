// A custom component: the template and the CSS are its other two parts;
// this runs once where it is shown. ctx.root holds the template, ctx.props
// what the page or the form gives it, ctx.record the record of a form.

/** @param {nx.ComponentContext} ctx */
export default async function (ctx) {
  const out = ctx.root.querySelector('[data-out]');
  if (out) out.textContent = ctx.record ? `#${ctx.record.id}` : (ctx.props.text ?? '');
}
