// The browser API of No50kyear scripts (plan 5.5). Generated for one app:
// the tables and fields below this part are the ones you may use.

declare namespace nx {
  /** The tables of this app by internal name: what is read, what is written. */
  interface Tables {}

  type Name = keyof Tables & string;
  type Read<K extends Name> = Tables[K] extends { read: infer R } ? R : never;
  type Write<K extends Name> = Tables[K] extends { write: infer W } ? W : never;
  type Order<K extends Name> = (keyof Read<K> & string) | `-${keyof Read<K> & string}`;

  /** A record as you may read it. Exact numbers are decimal text ("12.50"). */
  interface Record<K extends Name> {
    readonly table: K;
    readonly id: number;
    /** Its revision: a change made from an older one is refused. */
    readonly rev: number;
    readonly created_at: string;
    readonly updated_at: string;
    readonly fields: Read<K>;
    /** Changes fields; answers the record as it is afterwards. */
    update(changes: Partial<Write<K>>): Promise<Record<K>>;
    delete(): Promise<void>;
    /** The record as it is now. */
    reload(): Promise<Record<K>>;
  }

  /** Records of a table: chain the conditions, then ask with all(), first() or get(). */
  interface Query<K extends Name> {
    /** Fields equal to these values (null: empty), all of them. */
    where(equal: Partial<Read<K>>): Query<K>;
    /** A condition as an expression of the AST, as the filter builder makes it. */
    filter(expression: object): Query<K>;
    /** Records with these words. */
    search(words: string): Query<K>;
    /** Up to three fields; a "-" in front for descending. */
    orderBy(...keys: Order<K>[]): Query<K>;
    /** At most this many (1 to 500; 50 if not said). */
    limit(count: number): Query<K>;
    all(): Promise<Record<K>[]>;
    first(): Promise<Record<K> | null>;
    get(id: number): Promise<Record<K>>;
    create(fields: Partial<Write<K>>): Promise<Record<K>>;
  }

  /** Where a button was pressed. */
  interface ButtonContext {
    readonly app: string;
    readonly table: Name | null;
    /** The record of the form, or of the row. */
    readonly record: number | null;
    readonly view: string | null;
    readonly button: HTMLElement;
  }

  /** Where a custom component is shown (plan 7.3). */
  interface ComponentContext {
    readonly app: string;
    /** Holds the template: the shadow root of the component, or the body of its frame. */
    readonly root: ShadowRoot | HTMLElement;
    /** The values the page or the form gives the props the component declares. */
    readonly props: { readonly [prop: string]: string };
    /** The parameters of the page (its query string). */
    readonly params: { readonly [param: string]: string };
    /** The table of the form; null on a page. */
    readonly table: Name | null;
    /** The record of the form as you may read it; null on a page or for a new record. */
    readonly record: Record<Name> | null;
    /** The same as the global nx; in a sandbox only reading records, toast and openRecord. */
    readonly nx: Api;
  }

  /** The page of the app that was opened. */
  interface OpenContext {
    readonly app: string;
    readonly path: string;
  }

  /** What a refused request throws: the server's message, in the user's language. */
  interface Failure extends Error {
    /** The HTTP status in the browser; 0 on the server. */
    readonly status: number;
    readonly code: string;
    readonly fields: { field: string; code: string; message: string }[];
  }

  interface HttpOptions {
    /** GET if not said. */
    method?: "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD";
    headers?: { [name: string]: string };
    /** Text as it is; anything else is sent as JSON. */
    body?: unknown;
  }

  /** What the other server answered, whatever its status. */
  interface HttpAnswer {
    readonly status: number;
    /** The status is 2xx. */
    readonly ok: boolean;
    /** By lower-case name; no cookies. */
    readonly headers: { readonly [name: string]: string };
    readonly body: string;
    /** The body read as JSON. */
    json(): any;
  }

  /** What a connection's action answered, whatever its status. */
  interface ConnectionAnswer {
    readonly status: number;
    /** The status is 2xx. */
    readonly ok: boolean;
    /** The body: read as JSON where it is JSON, text otherwise. */
    readonly body: any;
  }

  interface Connection {
    /**
     * Calls an action of the connection: `{name}` in its path takes the
     * input's value, the rest goes as query (GET, DELETE) or JSON body.
     */
    invoke(action: string, input?: { [name: string]: unknown }): Promise<ConnectionAnswer>;
  }

  interface AiOptions {
    /** What the model is told before the prompt. */
    system?: string;
  }

  interface Ai {
    /** The model's answer as text. */
    text(prompt: string, options?: AiOptions): Promise<string>;
    /**
     * A JSON object that fits `schema` (a JSON schema; checked are its
     * `required` names and the types of its `properties`, one level). An
     * answer that does not fit is an `nx.Failure` with status 503.
     */
    object<T = { [name: string]: unknown }>(
      prompt: string,
      schema: { [key: string]: unknown },
      options?: AiOptions,
    ): Promise<T>;
  }

  interface Api {
    table<K extends Name>(name: K): Query<K>;
    record<K extends Name>(table: K, id: number): Promise<Record<K>>;
    /**
     * A request this server makes for the script, only to the addresses the
     * operator allows; redirects are not followed, up to 2 MB each way,
     * 15 seconds.
     */
    http(url: string, options?: HttpOptions): Promise<HttpAnswer>;
    /**
     * A connection of the workspace by its internal name (in page scripts;
     * whom it lets call it is set on its page). The credentials stay on
     * the server.
     */
    connection(name: string): Connection;
    /**
     * The language model of the installation (in page scripts, where the
     * workspace has switched the AI functions on; every request is in its
     * log and counts against its hourly limit).
     */
    ai: Ai;
    ui: {
      alert(text: string): Promise<void>;
      confirm(text: string): Promise<boolean>;
      toast(text: string): void;
      openRecord(table: Name, id: number): void;
      openTable(table: Name, view?: string): void;
      /** Shows the page again with what is in the database now. */
      refresh(): void;
    };
    files: {
      /** The address of a file (a value of a file field). */
      url(id: number): string;
      /**
       * A link that gives a file you may have to anyone who has it, for
       * `days` (1 to 90; 7 if not said). Shown this once.
       */
      share(id: number, options?: { days?: number }): Promise<{ readonly url: string; readonly expires: string }>;
      /** Ends the links to a file you may end (yours; all, for an administrator); how many. */
      unshare(id: number): Promise<number>;
    };
    share: {
      /**
       * A read-only public link to a saved view, for administrators of the
       * workspace: anyone with its address sees the view's records and
       * fields as they are now, without a login. `expires`: the last day it
       * works, as `YYYY-MM-DD`; `files`: file fields shown, with their files;
       * `data`: the records also as `url + '/data/records.csv'` and `.json`.
       * The address is given this once.
       */
      view(
        table: Name,
        view: string,
        options?: { label?: string; expires?: string; files?: boolean; data?: boolean },
      ): Promise<{ readonly url: string }>;
    };
    export: {
      csv(table: Name, view?: string): void;
      xlsx(table: Name, view?: string): void;
      json(table: Name, view?: string): void;
    };
    print: {
      /** The PDF of a record through a print layout, by its internal name. */
      record(table: Name, id: number, layout: string): void;
    };
    user: {
      readonly id: string;
      readonly name: string;
      readonly email: string;
      readonly roles: readonly string[];
      hasRole(role: string): boolean;
    };
    /** Writes to the browser's console, or on the server to its log. */
    log(...values: unknown[]): void;
    /** What a refused call throws; `instanceof nx.Failure` tells it apart. */
    Failure: FailureClass;
  }

  /** A mail of a server script, sent after its write is saved. */
  interface Mail {
    to: string;
    subject: string;
    text: string;
    /** Cleaned like rich text before it is sent. */
    html?: string;
  }

  /** What a queued request hands to the script named by `then` (since 1.3). */
  interface QueuedHttpAnswer {
    readonly url: string;
    /** The status is 2xx. */
    readonly ok: boolean;
    /** null when no answer came. */
    readonly status: number | null;
    readonly headers: { readonly [name: string]: string };
    /** The body as text; null if larger than 256 KB (`truncated`). */
    readonly body: string | null;
    readonly truncated?: boolean;
    /** The error code when there was no answer. */
    readonly error?: string;
  }

  /** What a queued call hands to the script named by `then`. */
  interface QueuedAnswer {
    readonly call: number;
    readonly connection: string;
    readonly action: string;
    /** The status is 2xx. */
    readonly ok: boolean;
    /** null when the other system did not answer at all. */
    readonly status: number | null;
    /** As in `ConnectionAnswer`; null if larger than 256 KB (`truncated`). */
    readonly body: any;
    readonly truncated?: boolean;
    /** The error code when there was no answer. */
    readonly error?: string;
  }

  interface QueuedConnection {
    /**
     * Puts a call of an action in the queue, made after the change is
     * saved (not at all if it is refused). The answer goes to the server
     * script `then` of the same app, as a `QueuedAnswer`.
     */
    invoke(
      action: string,
      input?: { [name: string]: unknown },
      options?: { then?: string },
    ): Promise<{ call: number }>;
  }

  /**
   * `nx` of server scripts: records as in the browser, mail, the log, and
   * connections and requests through the queue (made after the write is
   * saved); no dialogs and no files (they run in the write).
   */
  interface ServerApi {
    table<K extends Name>(name: K): Query<K>;
    record<K extends Name>(table: K, id: number): Promise<Record<K>>;
    mail: { send(mail: Mail): Promise<void> };
    /** A connection of the workspace, called through the queue (since 1.2). */
    connection(name: string): QueuedConnection;
    /**
     * A request put in the queue (since 1.3): made once after the change is
     * saved, only to the addresses the operator allows; the answer goes to
     * the server script `then` of the same app, as a `QueuedHttpAnswer`.
     */
    http(url: string, options?: HttpOptions & { then?: string }): Promise<{ queued: number }>;
    /** Writes to the server's log. */
    log(...values: unknown[]): void;
    Failure: FailureClass;
  }

  interface FailureClass {
    new (...args: never[]): Failure;
    readonly prototype: Failure;
  }
}

declare const nx: nx.Api;
