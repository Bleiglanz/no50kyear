// Runs on the server: as the action "run a script" of an automation, on a
// schedule, or for the calls of an inbound webhook. input says what set it
// going: event, table and record for an automation, body for a webhook.
// nx works in the same transaction: nx.table(name).where({...}).all(),
// nx.record(table, id), .create(fields), record.update(changes),
// record.delete(), nx.mail.send({ to, subject, text }).
// What it throws refuses the change.
export default async function (input) {
  // const item = await nx.record('items', input.record.fields.item);
}
