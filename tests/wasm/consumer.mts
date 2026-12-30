import { instantiate } from './web-bindings.mjs';
import { instantiate as bridge } from './bridge.mjs';

declare const source: BufferSource;
const { exports: api } = await instantiate(source, {
    report(bytes) { return bytes.length; }
});
const length: number = api.greet('世界');
api.scale(new Int32Array([length]), 2);
const { exports: extra } = await bridge(source, {
    dx_web_write(fd, bytes) { console.log(fd, new TextDecoder().decode(bytes)); },
    change(items, count) {
        count.value += items.length;
        return 42n;
    }
});
extra.mutate({flag: false, large: 1n, count: 2, pair: [1, 2]});
const result: bigint = extra.wide(42n);
// @ts-expect-error u64 requires bigint
extra.wide(42);
// @ts-expect-error mutable buffers cannot be strings
extra.update('hello', 1);
const stamp: bigint = extra.metrics({x: 1, time: -5n, scale: 2, color: 0}, new Float32Array(2), 0);
const tint: number = extra.color(0xffff_ffff);
// @ts-expect-error i64 requires a bigint
extra.timestamp(-2);
