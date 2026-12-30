# M5 模块、枚举、FFI 和库

- MOD-01 文件顶层 mod foo; 从相邻 foo.dx 读入同包定义。支持传递依赖，同一文件只处理一次，拒绝环。包内共享名字空间，重复声明与冲突实现报错。所有文件在函数体检查前完成登记。磁盘路径由入口文件决定。
- ENUM-01 enum Option<T> { None, Some(T) } 的变体带零或一个值。构造 Option::Some(x)，无从推断时写 Option::None::<i32>()。变体不允许普通字段访问。标记与各负载槽组成布局，仅活动变体拥有负载，未选中的负载不析构。
- MATCH-01 match e { Some(x) => x, None => 0 } 按值求值一次，分支必须覆盖全部变体且不重复。只执行选中分支，正常分支同型，提前退出按 M2 清理。初版仅允许绑定 Copy 负载，非 Copy 负载允许 _ 忽略或 ref 借用。绑定限当前分支使用。
- FFI-01 使用 extern fn 导入主机符号，export fn 导出 C ABI 函数。共享记录使用 #[repr(C)]。详见 [Rust 双向调用与类型契约](ffi.md)。
- LIB-01 库使用显式模块加载。固定容量存储不重新分配，超限 trap。Arena 节点只在存储存活且未移动时可引用。测试使用带跨节点引用的分词样例。

测试见 tests/modules.rs。

- PKG-01 dep foo; 把相邻文件作为独立源码包合并。impl 的 Trait 或最外层类型必须来自该包，合并后重复实现报错。内置 core、memory、stack、arena、persist 在同名文件不存在时可用。

- MOD-02 配置条件和显式 use 清单控制加载时机，见[按需编译](demand.md)。
