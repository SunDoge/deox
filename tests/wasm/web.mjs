import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { instantiate as loadWeb } from './web-bindings.mjs';
import { instantiate as loadBridge } from './bridge.mjs';

const max = 0xffff_ffff_ffff_ffffn;
for (const opt of ['0', '2', 's', 'z']) {
    const webBytes = readFileSync(`web${opt}.wasm`);
    const messages = [];
    const web = await loadWeb(new Response(webBytes), {
        report(data) {
            messages.push(new TextDecoder('utf-8', {fatal:true}).decode(data));
            return data.length;
        }
    });
    assert.equal(web.exports.add(40, 2), 42);
    assert.equal(web.exports.greet('世界'), 13);
    assert.deepEqual(messages, ['Hello, 世界']);
    const numbers = new Int32Array([1, -3, 21]);
    web.exports.scale(numbers, 2);
    assert.deepEqual([...numbers], [2, -6, 42]);
    const empty = [];
    web.exports.scale(empty, 12);
    assert.equal(empty.length, 0);
    assert.throws(() => web.exports.scale(new Uint8Array(2), 1), TypeError);

    const src = readFileSync(`bridge${opt}.wasm`);
    const module = await WebAssembly.compile(src);
    assert.deepEqual(WebAssembly.Module.imports(module).map(x => x.name).sort(), ['change', 'dx_web_now', 'dx_web_write']);
    const writes = [];
    const { exports: api, memory, instance } = await loadBridge(module, {
        dx_web_write(fd, bytes) {
            writes.push([fd, new TextDecoder().decode(bytes)]);
        },
        change(items, count) {
            items[1] += items[0];
            count.value += 1;
            return max;
        }
    });
    assert.equal(typeof api.interval(), 'bigint');
    assert.ok(api.interval() >= 0n);
    assert.equal(api.parse_amount(' 7.75e-1 '), 0.775);
    assert.equal(api.parse_amount('bad'), -1);
    assert.equal(api.index_overflow('4294967296'), true);
    api.label(59.875);
    assert.deepEqual(writes, [[1,"FPS: 59.88 中文\n"], [2,"[INFO] ticks 42\n"]]);
    const record = {flag:false, large:0n, count:8, pair:[2,40]};
    api.mutate(record);
    assert.equal(record.flag,true);
    assert.equal(record.large,max);
    assert.equal(record.count,9);
    assert.deepEqual([...record.pair],[2,42]);
    const metrics = {x:1, time:-1n, scale:3.125, color:0};
    const points = new Float32Array([2.5]);
    assert.equal(api.metrics(metrics, points, 0xffffffff), -2n);
    assert.deepEqual(metrics, {x:3.5, time:-2n, scale:-3.125, color:0xffffffff});
    assert.equal(points[0],3.5);
    assert.equal(api.color(0xffffffff),0xffffffff);
    assert.equal(api.timestamp(-(1n<<63n)), -(1n<<63n));
    assert.throws(()=>api.timestamp(1n<<63n),RangeError);
    assert.throws(()=>api.channel(2**32),WebAssembly.RuntimeError);
    assert.throws(()=>api.channel(NaN),WebAssembly.RuntimeError);
    assert.throws(()=>api.single("2"),TypeError);
    assert.equal(api.round_single(-1.5), -2);
    assert.equal(api.round_single(-0.125), -0);
    assert.equal(api.round_double(2.5), 3);
    assert.equal(api.round_double(Infinity), Infinity);
    assert.equal(api.snap(0.75), 1.5);
    assert.equal(api.snap(1.5), 2);
    assert.equal(api.snap(-1), 0);
    assert.equal(api.channel(42.9),42);
    assert.equal(api.channel(-0.5),0);
    assert.equal(api.single(-3.5),-1.5);
    assert.equal(api.fraction(-0,1), -0);
    assert.equal(api.fraction(1,0),NaN);
    assert.equal(api.fraction(1,Infinity),1);
    assert.equal(api.fraction(1,Number.MIN_VALUE),0);
    assert.equal(api.wide(max),max);
    assert.equal(api.maybe_address(0),0);
    const address = api.message_addr();
    assert.ok(address > 0);
    assert.equal(api.first_byte(api.maybe_address(address)),42);
    assert.throws(()=>api.first_byte(0),WebAssembly.RuntimeError);
    assert.equal(api.offset(0xffff_fffe),0xffff_ffff);
    const words = new Uint16Array([65535]);
    assert.equal(api.widths(-128, -32768, words, 2147483647), -2147483648);
    assert.equal(words[0], 32639);
    assert.throws(()=>api.widths(128, 0, words, 0),RangeError);
    assert.throws(()=>api.widths(0, -32769, words, 0),RangeError);
    assert.throws(()=>api.widths(0, 0, [65536], 0),RangeError);
    assert.throws(()=>api.widths(0, 0, words, 2147483648),RangeError);
    assert.equal(api.narrow(0xffff_ffffn),0xffff_ffff);
    assert.equal(api.shift(31),0x8000_0000);
    assert.throws(()=>api.offset(-1),RangeError);
    assert.throws(()=>api.offset(0x1_0000_0000),RangeError);
    assert.throws(()=>api.wide(-1n),RangeError);
    assert.throws(()=>api.update([1,2],256),RangeError);
    assert.throws(()=>api.offset(0xffff_ffff),WebAssembly.RuntimeError);
    assert.throws(()=>api.narrow(0x1_0000_0000n),WebAssembly.RuntimeError);
    assert.throws(()=>api.signed(0x8000_0000),WebAssembly.RuntimeError);
    assert.throws(()=>api.shift(32),WebAssembly.RuntimeError);
    assert.throws(()=>api.fail([1]),WebAssembly.RuntimeError);
    const start = memory.buffer.byteLength;
    const arr = new Uint8Array(start + 200).fill(40);
    api.update(arr, 2);
    assert.ok(arr.every(x=>x===42));
    assert.ok(memory.buffer.byteLength > start);
    const high = memory.buffer.byteLength;
    for (let i=0;i<8;i++) api.update(arr, 1);
    assert.equal(arr[0],50);
    assert.equal(memory.buffer.byteLength,high);
    const {deox_alloc, deox_free} = instance.exports;
    assert.equal(deox_alloc(-1),0);
    const p = deox_alloc(128);
    assert.ok(p && p%8===0);
    deox_free(p);
    assert.equal(deox_alloc(128),p);
    deox_free(p);
    console.log(`-O${opt}: Node.js checks passed, web module ${webBytes.length} bytes`);
}
