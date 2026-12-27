// Just enough WASI preview 1 to run the `tessera` command: arguments, standard
// streams, clocks, and a read-only directory of files held in memory.

const OK = 0, BADF = 8, INVAL = 28, NOENT = 44, NOSYS = 52, NOTDIR = 54, ROFS = 69;
const CHAR_DEVICE = 2, DIRECTORY = 3, REGULAR = 4;
const ROOT_FD = 3;

class Exit extends Error {
  constructor(code) {
    super(`exit ${code}`);
    this.code = code;
  }
}

/** Run one command. `files` maps names to text. Returns {code, stdout, stderr, ms}. */
export function runCommand(module, args, { files = {}, stdin = "" } = {}) {
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const argv = ["tessera", ...args].map((arg) => encoder.encode(`${arg}\0`));
  const env = ["TERM=dumb", "NO_COLOR=1"].map((pair) => encoder.encode(`${pair}\0`));
  const disk = new Map(Object.entries(files).map(([name, text]) => [name, encoder.encode(text)]));
  const output = { 1: [], 2: [] };
  const open = new Map([[0, { bytes: encoder.encode(stdin), at: 0 }]]);
  let nextFd = ROOT_FD + 1;
  let memory;

  const view = () => new DataView(memory.buffer);
  const bytes = (at, length) => new Uint8Array(memory.buffer, at, length);
  const pathAt = (at, length) =>
    decoder.decode(bytes(at, length)).split("/").filter((part) => part && part !== ".").join("/");
  const vectors = (at, count) =>
    Array.from({ length: count }, (_, i) => {
      const v = view();
      return bytes(v.getUint32(at + i * 8, true), v.getUint32(at + i * 8 + 4, true));
    });
  const list = (items) => ({
    sizes(count, size) {
      view().setUint32(count, items.length, true);
      view().setUint32(size, items.reduce((n, item) => n + item.length, 0), true);
      return OK;
    },
    get(pointers, buffer) {
      items.forEach((item, i) => {
        view().setUint32(pointers + i * 4, buffer, true);
        bytes(buffer, item.length).set(item);
        buffer += item.length;
      });
      return OK;
    },
  });
  const filestat = (at, type, size) => {
    bytes(at, 64).fill(0);
    view().setUint8(at + 16, type);
    view().setBigUint64(at + 24, 1n, true);
    view().setBigUint64(at + 32, BigInt(size), true);
    return OK;
  };

  const wasi = {
    args_sizes_get: list(argv).sizes,
    args_get: list(argv).get,
    environ_sizes_get: list(env).sizes,
    environ_get: list(env).get,
    clock_time_get(id, _precision, at) {
      const ms = id === 0 ? Date.now() : performance.now();
      view().setBigUint64(at, BigInt(Math.round(ms * 1e6)), true);
      return OK;
    },
    random_get(at, length) {
      for (let done = 0; done < length; done += 65536)
        crypto.getRandomValues(bytes(at + done, Math.min(65536, length - done)));
      return OK;
    },
    proc_exit(code) {
      throw new Exit(code);
    },
    fd_prestat_get(fd, at) {
      if (fd !== ROOT_FD) return BADF;
      view().setUint32(at, 0, true);
      view().setUint32(at + 4, 1, true);
      return OK;
    },
    fd_prestat_dir_name(fd, at) {
      if (fd !== ROOT_FD) return BADF;
      bytes(at, 1)[0] = 47; // "/"
      return OK;
    },
    fd_fdstat_get(fd, at) {
      if (fd > 2 && fd !== ROOT_FD && !open.has(fd)) return BADF;
      bytes(at, 24).fill(0);
      view().setUint8(at, fd <= 2 ? 0 : fd === ROOT_FD ? DIRECTORY : REGULAR);
      view().setBigUint64(at + 8, 0xffffffffn, true);
      view().setBigUint64(at + 16, 0xffffffffn, true);
      return OK;
    },
    fd_filestat_get(fd, at) {
      if (fd <= 2) return filestat(at, CHAR_DEVICE, 0);
      if (fd === ROOT_FD) return filestat(at, DIRECTORY, 0);
      return open.has(fd) ? filestat(at, REGULAR, open.get(fd).bytes.length) : BADF;
    },
    path_filestat_get(fd, _flags, path, length, at) {
      if (fd !== ROOT_FD) return BADF;
      const name = pathAt(path, length);
      if (!name) return filestat(at, DIRECTORY, 0);
      return disk.has(name) ? filestat(at, REGULAR, disk.get(name).length) : NOENT;
    },
    path_open(fd, _lookup, path, length, _create, _rights, _inheriting, _flags, at) {
      if (fd !== ROOT_FD) return BADF;
      const name = pathAt(path, length);
      if (!name) {
        view().setUint32(at, ROOT_FD, true);
        return OK;
      }
      if (!disk.has(name)) return NOENT;
      open.set(nextFd, { bytes: disk.get(name), at: 0 });
      view().setUint32(at, nextFd++, true);
      return OK;
    },
    fd_read(fd, iovs, count, at) {
      const file = open.get(fd);
      if (!file) return BADF;
      let total = 0;
      for (const target of vectors(iovs, count)) {
        const part = file.bytes.subarray(file.at, file.at + target.length);
        target.set(part);
        file.at += part.length;
        total += part.length;
      }
      view().setUint32(at, total, true);
      return OK;
    },
    fd_write(fd, iovs, count, at) {
      if (!output[fd]) return BADF;
      let total = 0;
      for (const source of vectors(iovs, count)) {
        output[fd].push(source.slice());
        total += source.length;
      }
      view().setUint32(at, total, true);
      return OK;
    },
    fd_seek(fd, offset, whence, at) {
      const file = open.get(fd);
      if (!file) return BADF;
      const next = [0, file.at, file.bytes.length][whence] + Number(offset);
      if (!(next >= 0)) return INVAL;
      file.at = next;
      view().setBigUint64(at, BigInt(next), true);
      return OK;
    },
    fd_readdir(fd, _buffer, _length, _cookie, at) {
      if (fd !== ROOT_FD) return NOTDIR;
      view().setUint32(at, 0, true);
      return OK;
    },
    fd_close(fd) {
      if (fd > ROOT_FD) open.delete(fd);
      return OK;
    },
    fd_sync: () => OK,
    path_readlink: () => INVAL,
    // Only sleeping is supported: one clock to wait for. This runs in a worker,
    // so waiting in a loop doesn't freeze the page.
    poll_oneoff(subscription, event, count, at) {
      if (count !== 1 || view().getUint8(subscription + 8) !== 0) return NOSYS;
      const absolute = view().getUint16(subscription + 40, true) & 1;
      const clock = view().getUint32(subscription + 16, true) === 0 ? Date : performance;
      const until = Number(view().getBigUint64(subscription + 24, true)) / 1e6 + (absolute ? 0 : clock.now());
      while (clock.now() < until);
      const user = view().getBigUint64(subscription, true);
      bytes(event, 32).fill(0);
      view().setBigUint64(event, user, true);
      view().setUint32(at, 1, true);
      return OK;
    },
  };
  for (const name of ["path_create_directory", "path_link", "path_remove_directory", "path_rename", "path_unlink_file"])
    wasi[name] = () => ROFS;
  // The compiler imports every call that some part of it could make, such as sockets.
  for (const { name } of WebAssembly.Module.imports(module)) wasi[name] ??= () => NOSYS;

  const started = performance.now();
  const instance = new WebAssembly.Instance(module, { wasi_snapshot_preview1: wasi });
  memory = instance.exports.memory;
  let code = 0;
  try {
    instance.exports._start();
  } catch (error) {
    if (!(error instanceof Exit)) throw error;
    code = error.code;
  }
  const ms = performance.now() - started;
  const text = (chunks) => {
    const all = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const chunk of chunks) {
      all.set(chunk, at);
      at += chunk.length;
    }
    return decoder.decode(all);
  };
  return { code, stdout: text(output[1]), stderr: text(output[2]), ms };
}
