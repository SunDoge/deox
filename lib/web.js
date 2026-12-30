// Descriptors come from the compiler. All addresses index wasm32 linear memory.
const arrays = { u8: Uint8Array, i8: Int8Array, i16: Int16Array, u16: Uint16Array,
    i32: Int32Array, usize: Uint32Array, u32: Uint32Array,
    i64: BigInt64Array, u64: BigUint64Array, f32: Float32Array, f64: Float64Array };
const widths = { u8: 1, i8: 1, i16: 2, u16: 2, bool: 1, i32: 4, usize: 4, u32: 4, i64: 8, u64: 8, f32: 4, f64: 8 };
const encoder = new TextEncoder();
function size(t) {
    if (Array.isArray(t)) return size(t[1]) * t[2];
    return widths[t] ?? records[t][0];
}
function scalar(t, v) {
    if (t === "void") return undefined;
    if (t === "bool") {
        if (typeof v !== "boolean") throw new TypeError("expected boolean");
        return Number(v);
    }
    if (t === "f32" || t === "f64") {
        if (typeof v !== "number") throw new TypeError("expected " + t);
        return v;
    }
    if (t === "i64") {
        if (typeof v !== "bigint" || BigInt.asIntN(64, v) !== v) throw new RangeError("expected i64 bigint");
        return v;
    }
    if (t === "u64") {
        if (typeof v !== "bigint" || BigInt.asUintN(64, v) !== v) throw new RangeError("expected u64 bigint");
        return v;
    }
    const signed = t.startsWith("i");
    const limit = 2 ** (8 * widths[t] - Number(signed));
    if (!Number.isInteger(v) || v < (signed ? -limit : 0) || v >= limit)
        throw new RangeError("expected " + t);
    return v;
}
function fromWasm(t, v) {
    if (t === "void") return undefined;
    if (t === "bool") return !!v;
    if (t === "u64") return BigInt.asUintN(64, v);
    return t === "usize" || t === "u32" ? v >>> 0 : v;
}
function read(view, t, p) {
    if (Array.isArray(t)) return readArray(view, t[1], p, t[2]);
    if (records[t]) return Object.fromEntries(records[t][1].map(([name, off, type]) =>
        [name, read(view, type, p + off)]));
    switch (t) {
        case "u8": return view.getUint8(p);
        case "i8": return view.getInt8(p);
        case "i16": return view.getInt16(p, true);
        case "u16": return view.getUint16(p, true);
        case "bool": return !!view.getUint8(p);
        case "i32": return view.getInt32(p, true);
        case "f32": return view.getFloat32(p, true);
        case "f64": return view.getFloat64(p, true);
        case "i64": return view.getBigInt64(p, true);
        case "u32": case "usize": return view.getUint32(p, true);
        case "u64": return view.getBigUint64(p, true);
    }
}
function write(view, t, p, v) {
    if (Array.isArray(t)) return writeArray(view, t[1], p, t[2], v);
    if (records[t]) {
        for (const [name, off, type] of records[t][1]) write(view, type, p + off, v[name]);
        return;
    }
    const x = scalar(t, v);
    switch (t) {
        case "bool": case "u8": view.setUint8(p, x); break;
        case "i8": view.setInt8(p, x); break;
        case "i16": view.setInt16(p, x, true); break;
        case "u16": view.setUint16(p, x, true); break;
        case "i32": view.setInt32(p, x, true); break;
        case "f32": view.setFloat32(p, x, true); break;
        case "f64": view.setFloat64(p, x, true); break;
        case "i64": view.setBigInt64(p, x, true); break;
        case "u32": case "usize": view.setUint32(p, x, true); break;
        case "u64": view.setBigUint64(p, x, true); break;
    }
}
function readArray(view, elem, p, n) {
    const stride = size(elem);
    if (p + n * stride > view.byteLength) throw new RangeError("invalid Wasm slice");
    const C = arrays[elem] ?? Array;
    const result = new C(n);
    if (elem === "u8") result.set(new Uint8Array(view.buffer, p, n));
    else for (let i = 0; i < n; i++) result[i] = read(view, elem, p + i * stride);
    return result;
}
function writeArray(view, elem, p, n, value) {
    if ((!Array.isArray(value) && !(arrays[elem] && value instanceof arrays[elem])) || n !== value.length)
        throw new TypeError("expected array of length " + n);
    if (elem === "u8" && value instanceof Uint8Array) {
        new Uint8Array(view.buffer, p, n).set(value);
        return;
    }
    const stride = size(elem);
    for (let i = 0; i < n; i++) write(view, elem, p + i * stride, value[i]);
}
function borrowed(kind, elem, n) {
    return kind === "slice" ? ["array", elem, n] : elem;
}
function cell(t) { return typeof t === "string" && !!widths[t]; }

export async function instantiate(source, imports = {}) {
    const bytes = typeof Response !== "undefined" && source instanceof Response
        ? await source.arrayBuffer() : source;
    const module = bytes instanceof WebAssembly.Module ? bytes : await WebAssembly.compile(bytes);
    const env = Object.create(null);
    let raw;
    // Both allocation and callbacks can grow memory and detach an old view.
    const view = () => new DataView(raw.memory.buffer);
    for (const [name, host, result, params] of functions) {
        if (!host || !Object.hasOwn(imports, name)) continue;
        const fn = imports[name];
        if (typeof fn !== "function") throw new TypeError("invalid import " + name);
        env[name] = (...args) => {
            const changes = [];
            let i = 0;
            const values = params.map(t => {
                const x = args[i++];
                if (!Array.isArray(t)) return fromWasm(t, x);
                const [kind, elem, mutable] = t;
                const type = borrowed(kind, elem, kind === "slice" ? args[i++] >>> 0 : 0);
                const p = x >>> 0;
                const data = read(view(), type, p);
                const value = cell(type) ? {value: data} : data;
                if (mutable) changes.push(() => write(view(), type, p, cell(type) ? value.value : value));
                return value;
            });
            const answer = fn(...values);
            if (answer && typeof answer.then === "function") throw new TypeError("expected synchronous import");
            const v = scalar(result, answer);
            for (const change of changes) change();
            return v;
        };
    }
    // A host callback gets its own bytes, safe to retain over memory.grow.
    if (!env.dx_web_write) env.dx_web_write = (fd, start, n) => {
        const data = new Uint8Array(raw.memory.buffer, start >>> 0, n >>> 0).slice();
        if (imports.dx_web_write) imports.dx_web_write(fd, data);
        else if (typeof process !== "undefined" && process.stdout && process.stderr)
            (fd === 2 ? process.stderr : process.stdout).write(data);
        else (fd === 2 ? console.error : console.log)(new TextDecoder().decode(data).replace(/\n$/, ""));
        return n;
    };
    if (!env.dx_web_now) env.dx_web_now = () => BigInt(Math.floor(performance.now() * 1e6));
    const instance = await WebAssembly.instantiate(module, {env});
    raw = instance.exports;
    const exports = Object.create(null);
    for (const [name, host, result, params] of functions) {
        if (host) continue;
        if (typeof raw[name] !== "function") throw new TypeError("missing export " + name);
        exports[name] = (...values) => {
            if (values.length !== params.length) throw new TypeError("wrong argument count for " + name);
            const args = [], blocks = [], changes = [];
            try {
                for (let i = 0; i < values.length; ++i) {
                    const t = params[i];
                    let value = values[i];
                    if (!Array.isArray(t)) { args.push(scalar(t, value)); continue; }
                    const [kind, elem, mutable] = t;
                    if (kind === "slice" && elem === "u8" && !mutable && typeof value === "string")
                        value = encoder.encode(value);
                    const n = kind === "slice" ? scalar("usize", value.length) : 0;
                    const type = borrowed(kind, elem, n);
                    const bytes = size(type);
                    if (bytes > 2147483647) throw new RangeError("Wasm argument too large");
                    const p = raw.deox_alloc(bytes) >>> 0;
                    if (!p) throw new RangeError("Wasm allocation failed");
                    blocks.push(p);
                    args.push(p);
                    if (kind === "slice") args.push(n);
                    write(view(), type, p, cell(type) ? value.value : value);
                    if (mutable) changes.push(() => {
                        const updated = read(view(), type, p);
                        if (cell(type)) value.value = updated;
                        else if (ArrayBuffer.isView(value)) value.set(updated);
                        else Object.assign(value, updated);
                    });
                }
                const answer = raw[name](...args);
                for (const change of changes) change();
                return fromWasm(result, answer);
            } finally {
                for (const p of blocks) raw.deox_free(p);
            }
        };
    }
    return {instance, memory: raw.memory, exports};
}
