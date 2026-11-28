// Runs when a page of this app is opened.

/** @param {nx.OpenContext} ctx */
export default async function (ctx) {
  nx.log('opened', ctx.path);
}
