const DATABASE = "agendar.mail.draftFiles";
const STORE = "files";

interface StoredFile {
  name: string;
  type: string;
  lastModified: number;
  bytes: ArrayBuffer;
}

let database: Promise<IDBDatabase> | null = null;
let queue: Promise<unknown> = Promise.resolve();

function open(): Promise<IDBDatabase> {
  database ??= new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open(DATABASE, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("cannot open the draft files"));
  }).catch((cause: unknown) => {
    database = null;
    throw cause;
  });
  return database;
}

async function transact<T>(mode: IDBTransactionMode, run: (store: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  const db = await open();
  return new Promise<T>((resolve, reject) => {
    const transaction = db.transaction(STORE, mode);
    const request = run(transaction.objectStore(STORE));
    transaction.oncomplete = () => resolve(request.result);
    transaction.onerror = () => reject(transaction.error ?? new Error("cannot use the draft files"));
    transaction.onabort = () => reject(transaction.error ?? new Error("cannot use the draft files"));
  });
}

function enqueue<T>(work: () => Promise<T>, otherwise: T): Promise<T> {
  if (typeof indexedDB === "undefined") return Promise.resolve(otherwise);
  const result = queue.then(work).catch(() => otherwise);
  queue = result;
  return result;
}

export function putDraftFiles(key: string, files: readonly File[]): Promise<void> {
  const kept = [...files];
  return enqueue<void>(async () => {
    const stored: StoredFile[] = await Promise.all(
      kept.map(async (file) => ({
        name: file.name,
        type: file.type,
        lastModified: file.lastModified,
        bytes: await file.arrayBuffer(),
      })),
    );
    await transact("readwrite", (store) => store.put(stored, key));
  }, undefined);
}

export function removeDraftFiles(key: string): Promise<void> {
  return enqueue<void>(() => transact("readwrite", (store) => store.delete(key)), undefined);
}

export function clearDraftFiles(): Promise<void> {
  return enqueue<void>(() => transact("readwrite", (store) => store.clear()), undefined);
}

export function readDraftFiles(key: string): Promise<File[]> {
  return enqueue<File[]>(async () => {
    const stored = await transact("readonly", (store) => store.get(key) as IDBRequest<StoredFile[] | undefined>);
    return (stored ?? []).map(
      (file) => new File([file.bytes], file.name, { type: file.type, lastModified: file.lastModified }),
    );
  }, []);
}
