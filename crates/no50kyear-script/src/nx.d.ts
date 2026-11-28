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

  /** The page of the app that was opened. */
  interface OpenContext {
    readonly app: string;
    readonly path: string;
  }

  /** What a refused request throws: the server's message, in the user's language. */
  interface Failure extends Error {
    readonly status: number;
    readonly code: string;
    readonly fields: { field: string; code: string; message: string }[];
  }

  interface Api {
    table<K extends Name>(name: K): Query<K>;
    record<K extends Name>(table: K, id: number): Promise<Record<K>>;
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
    log(...values: unknown[]): void;
  }
}

declare const nx: nx.Api;
