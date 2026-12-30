# 用 Deox 调用 Cairo 和 Pango

[graphics](../packages/graphics) 是一个普通的 Deox 包。它使用 [C 头文件导入](cffi.md)，所有权管理、参数校验和绘图 API 都写在 Deox 中。当前验证环境是 Linux x86-64。

## 渲染样张

在仓库根目录运行以下命令。图形环境独立安装，不需要窗口系统或 GPU。

```sh
pixi install --locked -e graphics
pixi run --locked -e graphics graphics
pixi run --locked -e graphics graphics-check
```

[示例](../examples/graphics/src/main.dx) 会写出 `target/graphics/poster.png`。标题按墨迹边界和首行基线定位。[山脊、海浪和帆船](../examples/graphics/src/landscape.dx) 由路径绘制，三角函数来自 `math.h`。图形环境提供 Noto Sans CJK 和拉丁字体。本机若安装了 Noto Serif CJK SC，标题优先使用该字体。不同机器的字形和像素结果可能不同。

`graphics-check` 运行[像素与排版测试](../packages/graphics/tests/render.dx)，比较本机在不同优化和检查模式下的输出，还验证预生成包和离线 Git 包。测试使用临时本地仓库。

## 给自己的项目添加依赖

在应用的 `deox.toml` 中声明本地路径，路径相对于清单。包也可以从 [Git 稀疏检出](packages.md) 安装。

```toml
[dependencies]
graphics = { path = "../deox/packages/graphics" }
```

如果已将 Deox 编译器放到 `PATH`，在有空白 `deox.toml` 的项目中也可以执行以下命令。`DEOX_REPO` 代表包含这个包的仓库地址或本地 Git 仓库绝对路径。

```sh
deox add graphics --git "$DEOX_REPO" --subdir packages/graphics
deox fetch --locked
```

将下面的内容保存到 `src/main.dx`，运行 `deox build --locked --offline src/main.dx -o draw`，再执行 `./draw`。Git 缓存仅提供源码。宿主仍需要 Clang、可查询 `pangocairo` 的 `pkg-config`、原生开发库和字体，也可以使用上面的 Pixi 环境。

```deox
import graphics::cairo;
import graphics::error;
import graphics::pango;
import std::core;

fn draw() -> core::Result<(), error::Error> {
    let image = cairo::Image::new(420, 110)?;
    let mut ctx = cairo::Context::new(&image)?;
    ctx.rgb(0.97, 0.95, 0.90);
    ctx.paint();
    let font = pango::Font::new("Noto Sans CJK SC", 32.0)?;
    let mut text = pango::Layout::new(&ctx)?;
    text.font(&font);
    text.text("你好，Deox")?;
    let size = text.metrics();
    ctx.rgb(0.08, 0.22, 0.27);
    text.show(&mut ctx, 24.0, 66.0 - size.baseline);
    ctx.status()?;
    image.write_png("hello.png")
}

fn main() -> i32 {
    match draw() { core::Result::Ok => 0, core::Result::Err(_) => 1 }
}
```

## 边界与所有权

- [依赖清单](../packages/graphics/deox.toml) 选用 `pango/pangocairo.h` 和 `pkg-config = ["pangocairo"]`，两个模块共享一份 `cairo_t` 声明。更换工具链时应重新检查目标 ABI 和依赖库版本。
- [cairo](../packages/graphics/src/cairo.dx) 管理 ARGB32 图像与上下文。构造器先接管 [Cairo 图像表面](https://www.cairographics.org/manual/cairo-Image-Surfaces.html) 和[绘图上下文](https://www.cairographics.org/manual/cairo-cairo-t.html)，再检查状态。出错时也会销毁对象。绘图后调用 `ctx.status()?`，再检查 `write_png` 的返回值。`image.pixel(x, y)` 先同步表面，再返回预乘透明度的 ARGB32 像素值，越界返回 `None`。
- [pango](../packages/graphics/src/pango.dx) 管理字体描述和 [PangoCairo 布局](https://docs.gtk.org/PangoCairo/func.create_layout.html)。`Font::new` 接受[像素字号](https://docs.gtk.org/Pango/method.FontDescription.set_absolute_size.html)。`Layout.text` 按字节长度传入切片，先用 [GLib](https://docs.gtk.org/glib/func.utf8_validate.html) 拒绝非法 UTF-8 和内嵌 NUL，失败时保留原文本。
- `metrics()` 返回[墨迹和逻辑矩形](https://docs.gtk.org/Pango/method.Layout.get_pixel_extents.html)、首行基线及行数。`width` 和 `unconstrained` 控制换行，`align` 和 `ellipsize` 控制对齐与省略号。切换绘图目标或变换后，测量前调用 `text.update(&ctx)`，`show` 绘制前会自行同步。
- 这层封装覆盖内存图像、路径、PNG 和文本排版。原生句柄仍有生命周期约束。例如 `Context.as_ptr()` 只借出句柄，调用方不能释放它或在上下文销毁后继续访问。
