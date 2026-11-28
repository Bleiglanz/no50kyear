// Runs when a button that names this script is pressed.
// ctx says where: the table, the record of the form or the row, the view.

/** @param {nx.ButtonContext} ctx */
export default async function (ctx) {
  nx.ui.toast(`${ctx.table ?? ''} ${ctx.record ?? ''}`);
}
