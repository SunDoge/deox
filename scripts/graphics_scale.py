"""Generate a graphics command workload using WebGPU project statistics.

Each module validates resource ranges and packs a short vector of commands.
Distribute type and function definitions over source files using counts from
wgpu 31.0.1, including its HAL, core, types, sync, bridge and Naga crates.
"""

from dataclasses import dataclass


@dataclass(frozen=True)
class Shape:
    files: int
    functions: int
    generic: int
    records: int
    second_plane: bool = False
    dense: bool = False


SIZES = {"linux": Shape(316, 4857, 442, 1265), "all": Shape(558, 7288, 560, 1829, True)}
SMALL = Shape(4, 48, 4, 12)


# The dense variant factors these expressions into a separate module shared
# by all batches. Generate both forms from the same arithmetic and keep the
# file, type, function and generic counts fixed. The oracle is independent.
LAYOUT = {
    "logical": ("vertex tag mask", "i32", "({} ^ {}) & {}"),
    "row": ("index rows", "i32", "{} % {}"),
    "column": ("index rows", "i32", "{} / {}"),
    "row_offset": ("base row pitch", "i32", "{} + {} * {}"),
    "lane": ("column view", "i32", "({} + {}) % 16"),
    "byte_offset": ("start lane stride", "i32", "{} + {} * {}"),
    "end_offset": ("start stride", "i32", "{} + {}"),
    "capacity": ("limit extra", "i32", "{} + {}"),
    "outside": ("end available", "bool", "{}>{}"),
    "region": ("begin stride", "i32", "{} / {}"),
    "slot": ("region tag view", "i32", "({} ^ {}) + {}"),
    "view": ("vertex shift", "i32", "({} >> {}) & 15"),
    "enabled": ("tag", "bool", "({} & 1)==0"),
    "swap": ("vertex", "bool", "({} & 7)==0"),
    "rotate": ("view", "i32", "({} + 8) & 15"),
    "alternate": ("index mask", "i32", "{} ^ {}"),
    "signature": ("encoded salt", "i32", "(({} * 33) ^ {}) % 65521"),
    "merge": ("code vertex", "i32", "{} ^ {}"),
    "reduce": ("total word", "i32", "({} * 17 + {}) % 65521"),
}


def layout_module():
    functions = []
    for name, (names, result, expr) in LAYOUT.items():
        args = names.split()
        params = ", ".join(f"{arg}:i32" for arg in args)
        functions.append(f"pub fn {name}({params})->{result} {{ {expr.format(*args)} }}")
    return "\n".join(functions) + "\n"


def share(total, count, i):
    return total * (i + 1) // count - total * i // count


def pages(shape):
    count = shape.files - 1 - int(shape.dense)
    shared = len(LAYOUT) if shape.dense else 0
    extra = shape.functions - 1 - count - shared - shape.generic - 3 * shape.records
    if not (count <= shape.generic <= shape.records and 0 <= extra <= shape.records):
        raise ValueError("workload shape cannot be distributed into nonempty batches")
    for i in range(count):
        start = shape.records * i // count
        stages = share(shape.records, count, i)
        yield start, stages, share(shape.generic, count, i), share(extra, count, i), shape


def fields(stage, delta):
    return {
        "offset": (stage * 97 + 31) % 4096,
        "stride": 4 * (1 + stage % 8),
        "pitch": 128 + 64 * (stage % 7),
        "rows": 1 + stage % 32,
        "tag": (stage * 127 + 47) % 65521,
        "mask": (1 << (4 + stage % 8)) - 1,
        "limit": 256 + (stage * 31 % 8192),
        "salt": (stage + 3) * 3 + (delta if stage == 0 else 0),
    }


def module(spec, rust, delta=0):
    start, count, selectors, helpers, shape = spec

    def op(name, *args):
        if shape.dense:
            return f"layout::{name}({', '.join(args)})"
        return LAYOUT[name][2].format(*args)

    option, some, none, vec = (
        ("Option", "Some", "None", "Vec")
        if rust
        else ("core::Option", "core::Option::Some", "core::Option::None", "mem::Vec")
    )
    lines = [] if rust else ["import std::core;", "import std::memory as mem;"]
    if shape.dense:
        lines.append("use crate::layout;" if rust else "import app::layout;")
    for k in range(selectors):
        lines.append(f"""fn choose{k}<T:Copy>(active:bool, primary:T, fallback:T)->T {{
    if active {{ primary }} else {{ fallback }}
}}""")
    init = []
    for k in range(count):
        idx = start + k
        record = f"Binding{idx}"
        selector = f"choose{k % selectors}"
        config = fields(idx, delta)
        fields_text = "\n".join(f"    {key}:i32," for key in config)
        last = op("signature", "encoded", "self.salt")
        helper = ""
        if k < helpers:
            helper = f"""
    fn checksum(&self, encoded:i32)->i32 {{
        {last}
    }}"""
            last = "self.checksum(encoded)"
        # Vary the way modules choose fallback commands and pack flags.
        select = "self.tag" if idx % 2 else "self.offset"
        fallback = "None" if rust else "core::Option::None()"
        # The larger profile represents longer backend-specific functions.
        # Fold a small multisample mask and handle a second binding plane.
        merged = op("merge", "code", "vertex")
        samples = (
            f"""
        let mut encoded={merged};
        let samples=1 + (view & 3);
        for i in 0..samples {{
            let bit=(self.tag >> i) & 1;
            let pattern=(self.mask + i) * (1 + bit);
            encoded=(encoded ^ pattern) & 65535;
        }}"""
            if idx % 3 == 0
            else f"""
        let encoded={merged};"""
        )
        plane = (
            f"""
        let stride={selector}(
            enabled,
            self.pitch,
            self.stride
        );
        let plane=self.checked(
            secondary ^ vertex,
            (view + 1) & 15,
            stride
        );
        let plane_code=match plane {{
            {some}(value)=>value,
            {none}=>self.salt
        }};
        let selected={selector}(
            swap,
            plane_code,
            secondary
        );
        let code=first ^ selected;"""
            if shape.second_plane
            else """
        let code=first;"""
        )
        lines.append(f"""struct {record} {{
{fields_text}
}}

impl {record} {{
    fn address(
        &self,
        vertex:i32,
        view:i32
    )->i32 {{
        let logical={op("logical", "vertex", "self.tag", "self.mask")};
        let row={op("row", "logical", "self.rows")};
        let column={op("column", "logical", "self.rows")};
        let start={op("row_offset", "self.offset", "row", "self.pitch")};
        let lane={op("lane", "column", "view")};
        {op("byte_offset", "start", "lane", "self.stride")}
    }}

    fn checked(
        &self,
        vertex:i32,
        view:i32,
        extra:i32
    )->{option}<i32> {{
        let begin=self.address(vertex, view);
        let end={op("end_offset", "begin", "self.stride")};
        let available={op("capacity", "self.limit", "extra")};
        if {op("outside", "end", "available")} {{
            return {fallback};
        }}
        let region={op("region", "begin", "self.stride")};
        {some}({op("slot", "region", "self.tag", "view")})
    }}
{helper}
    fn encode(
        &self,
        vertex:i32,
        commands:&mut {vec}<i32>
    )->i32 {{
        let view={op("view", "vertex", f"{1 + idx % 5}i32")};
        let enabled={op("enabled", "self.tag")};
        let swap={op("swap", "vertex")};
        let active={selector}(swap, enabled, !enabled);
        let extra={selector}(active, self.pitch, self.stride);
        let resource=self.checked(
            vertex,
            view,
            extra
        );
        let alternate={selector}(
            active,
            self.mask,
            self.tag
        );
        let rotated={op("rotate", "view")};
        let backup=self.checked(
            {op("alternate", "vertex", "alternate")},
            rotated,
            self.stride
        );
        let secondary=match backup {{
            {some}(index)=>index,
            {none}=>{select}
        }};
        let first=match resource {{
            {some}(index)=>index,
            {none}=>secondary
        }};{plane}{samples}
        let next={last};
        commands.push(next);
        next
    }}
}}""")
        values = [f"{key}: {v}" if rust else str(v) for key, v in config.items()]
        args = ",\n        ".join(values)
        ctor = record + ("{" if rust else "(") + "\n        " + args + "\n    " + ("}" if rust else ")")
        init.append(f"""    let slot{k}={ctor};
    n=slot{k}.encode(
        n,
        &mut commands
    );""")
    body = "\n".join(init)
    lines.append(f"""pub fn run(input:i32)->i32 {{
    let mut commands={vec}::<i32>::new();
    let mut n=input;
{body}
    let mut total=n;
    for i in 0usize..commands.len() {{
        let word=commands[i];
        total={op("reduce", "total", "word")};
    }}
    total
}}""")
    return "\n\n".join(lines) + "\n"


def project(root, shape, rust):
    ext = "rs" if rust else "dx"
    imports, calls, lines = [], [], 0
    if shape.dense:
        text = layout_module()
        (root / f"layout.{ext}").write_text(text)
        lines += text.count("\n")
        if rust:
            imports.append("mod layout;")
    for i, spec in enumerate(pages(shape)):
        name = f"batch_{i}"
        text = module(spec, rust)
        (root / f"{name}.{ext}").write_text(text)
        lines += sum(bool(x) for x in text.splitlines())
        imports.append(f"mod {name};" if rust else f"import app::{name};")
        calls.append(f"    n={name}::run(n);")
    return lines, imports, calls


def checked(s, vertex, view, extra, fallback):
    col, row = divmod((vertex ^ s["tag"]) & s["mask"], s["rows"])
    address = s["offset"] + row * s["pitch"] + ((col + view) % 16) * s["stride"]
    if address + s["stride"] <= s["limit"] + extra:
        return (address // s["stride"] ^ s["tag"]) + view
    return fallback


def reference(seed, shape, delta):
    n = seed
    for start, count, _, _, _ in pages(shape):
        commands = []
        for idx in range(start, start + count):
            s = fields(idx, delta)
            view = (n >> (1 + idx % 5)) & 15
            active = (s["tag"] % 2 == 0) == (n % 8 == 0)
            extra = s["pitch"] if active else s["stride"]
            alternate = s["mask"] if active else s["tag"]
            backup = checked(
                s, n ^ alternate, (view + 8) & 15, s["stride"], s["tag"] if idx % 2 else s["offset"]
            )
            code = checked(s, n, view, extra, backup)
            if shape.second_plane:
                stride = s["stride"] if s["tag"] % 2 else s["pitch"]
                plane = checked(s, backup ^ n, (view + 1) & 15, stride, s["salt"])
                code ^= plane if n % 8 == 0 else backup
            encoded = code ^ n
            if idx % 3 == 0:
                for i in range(1 + (view & 3)):
                    bit = s["tag"] >> i & 1
                    encoded = (encoded ^ ((s["mask"] + i) * (1 + bit))) & 65535
            n = (encoded * 33 ^ s["salt"]) % 65521
            commands.append(n)
        for word in commands:
            n = (n * 17 + word) % 65521
    return n
