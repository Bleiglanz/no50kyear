// SPDX-License-Identifier: MIT OR Apache-2.0

// The checker of the script editor (plan 5.5, FINAL-project C6): a worker
// that runs the TypeScript language service on the script being written,
// in JavaScript with checkJs, against the declarations of ES2023 and the
// DOM, the app's nx.d.ts (its tables and fields as the editor sees them)
// and the module of global functions. It answers what the editor asks —
// problems, completions, what a name is — and keeps nothing but the text
// it was last given.
//
// Messages: {id, type: 'init', typescript, lib, types, globals} first, then
// {id, type: 'check' | 'complete' | 'info', source, pos}; each is answered
// with {id, result} or {id, error}.

/* global ts, importScripts */

const files = new Map();
let versions = new Map();
let service = null;
const MAIN = '/main.js';

function set(name, text) {
  files.set(name, text);
  versions.set(name, (versions.get(name) || 0) + 1);
}

async function text(url) {
  const response = await fetch(url, { credentials: 'same-origin' });
  if (!response.ok) throw new Error(`${url}: ${response.status}`);
  return response.text();
}

async function init(message) {
  importScripts(message.typescript);
  const [lib, types, globals] = await Promise.all([
    text(message.lib),
    text(message.types),
    message.globals ? text(message.globals).catch(() => '') : Promise.resolve(null),
  ]);
  set('/lib.d.ts', lib);
  set('/nx.d.ts', types);
  if (globals !== null) set('/globals.js', globals);
  set(MAIN, '');
  const roots = ['/lib.d.ts', '/nx.d.ts', MAIN];
  const options = {
    allowJs: true,
    checkJs: true,
    noLib: true,
    noEmit: true,
    strict: false,
    types: [],
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
  };
  service = ts.createLanguageService(
    {
      getScriptFileNames: () => roots,
      getScriptVersion: (name) => String(versions.get(name) || 0),
      getScriptSnapshot: (name) =>
        files.has(name) ? ts.ScriptSnapshot.fromString(files.get(name)) : undefined,
      getCurrentDirectory: () => '/',
      getCompilationSettings: () => options,
      getDefaultLibFileName: () => '/lib.d.ts',
      fileExists: (name) => files.has(name),
      readFile: (name) => files.get(name),
      directoryExists: (name) => name === '/',
      getDirectories: () => [],
    },
    ts.createDocumentRegistry(),
  );
  return true;
}

function check(source) {
  set(MAIN, source);
  const all = [...service.getSyntacticDiagnostics(MAIN), ...service.getSemanticDiagnostics(MAIN)];
  return all.map((d) => ({
    from: d.start ?? 0,
    to: (d.start ?? 0) + (d.length ?? 0),
    severity: d.category === ts.DiagnosticCategory.Error ? 'error' : 'warning',
    message: ts.flattenDiagnosticMessageText(d.messageText, '\n'),
  }));
}

function complete(source, pos) {
  set(MAIN, source);
  const found = service.getCompletionsAtPosition(MAIN, pos, {
    includeCompletionsWithInsertText: true,
  });
  if (!found) return [];
  return found.entries.slice(0, 200).map((e) => ({
    label: e.name,
    kind: e.kind,
    insert: e.insertText,
  }));
}

function info(source, pos) {
  set(MAIN, source);
  const quick = service.getQuickInfoAtPosition(MAIN, pos);
  if (!quick) return null;
  return {
    from: quick.textSpan.start,
    to: quick.textSpan.start + quick.textSpan.length,
    text: ts.displayPartsToString(quick.displayParts),
    doc: ts.displayPartsToString(quick.documentation || []),
  };
}

let ready = null;

self.onmessage = async (event) => {
  const message = event.data;
  try {
    let result;
    if (message.type === 'init') {
      ready = init(message);
      result = await ready;
    } else {
      await ready;
      if (message.type === 'check') result = check(message.source);
      else if (message.type === 'complete') result = complete(message.source, message.pos);
      else if (message.type === 'info') result = info(message.source, message.pos);
    }
    self.postMessage({ id: message.id, result });
  } catch (error) {
    self.postMessage({ id: message.id, error: String(error?.message || error) });
  }
};
