# AGENTS

- 始终用中文回复。
- 不引入任何账号。Usage 仅考虑环境内的用量、远端环境和通用 MCP 来源。
- 花时间充分思考。
- 优先复用仓库现有的逻辑、类型、方法和 API。调整代码时保留现有调用者依赖的行为，除非任务明确要求改变。
- 只在用户要求、仓库要求或需要捕捉现有测试覆盖不到的特定回归时新增测试。
- 保持代码易读，使用清楚的命名和直接的控制流，避免压缩代码以及不必要的间接层与抽象。
- 禁止使用 `unwrap()`。使用 `?` 传播可恢复错误，对缺失值做显式处理。

## Rust 工程规则

- 选择或替换依赖时，必须尽可能使用无原生依赖的纯 Rust 库。检查默认特性和传递依赖，能满足项目需求时优先启用纯 Rust 后端，避免引入额外的 C/C++ 编译和链接步骤。
- 新建文件模块优先使用 `<module>.rs`，子模块放入同名 `<module>/` 目录。这是 Rust Reference 推荐的命名方式。[模块文件命名](https://doc.rust-lang.org/reference/items/modules.html#module-source-filenames)
- Cargo 支持用 `path` 声明本地依赖，成员可用 `workspace = true` 继承根清单中的 `[workspace.dependencies]`。沿用本仓库现有的 crate 边界，由使用方显式声明直接依赖。模块内部项保持私有，按实际调用范围选择 `pub(super)`、`pub(crate)` 或 `pub`。[Cargo workspace](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-dependencies-table) · [Cargo 路径依赖](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#specifying-path-dependencies) · [Rust 可见性](https://doc.rust-lang.org/reference/visibility-and-privacy.html)
- Rust 的 trait 对象通过虚表在运行时分派方法。trait 只包含调用方需要的操作。已有具体类型或泛型能满足调用时沿用它们，需要在运行时选择实现时可使用 `dyn Trait`。[Rust trait 对象](https://doc.rust-lang.org/reference/types/trait-object.html)
- Rust 的 dyn compatibility 要求可通过 trait 对象分派的方法使用调用方可知的返回类型。`async fn` 和 `-> impl Trait` 返回不透明类型，可用 `where Self: Sized` 将这类方法保留在 dyn 兼容的 trait 中供静态分派。确需动态调用异步方法时，可返回 `Pin<Box<dyn Future<Output = T> + '_>>`，按调用方需要添加 `Send`。[Rust dyn compatibility](https://doc.rust-lang.org/reference/items/traits.html#dyn-compatibility) · [标准库 Future](https://doc.rust-lang.org/std/future/trait.Future.html)
- 可恢复错误用 `Result` 传递，由能够处理的调用方决定如何恢复。`?` 按值取出 `Ok` 的内容，或将 `Err` 的内容经 `From` 转换后提前返回。只需查看已有结果时可用 `as_ref()` 借用。包装错误并补充上下文时，保留原始错误并通过 `Error::source` 提供原因。[Rust 错误传播](https://doc.rust-lang.org/book/ch09-02-recoverable-errors-with-result.html#propagating-errors) · [Result::as_ref](https://doc.rust-lang.org/std/result/enum.Result.html#method.as_ref) · [Error::source](https://doc.rust-lang.org/std/error/trait.Error.html#method.source)
- 标准库的 `Child` 离开作用域后，子进程仍可能继续运行。持有句柄的代码负责正常及异常路径的回收，可用 `wait` 或取得退出状态的 `try_wait`。需要强制终止时先 `kill`，再等待并回收。使用管道时按协议写入及关闭 `stdin`，同时读取已管道化的 `stdout` 和 `stderr`，避免缓冲区堵塞。需要收集完整的有限输出时可用 `wait_with_output`。[标准库 Child](https://doc.rust-lang.org/std/process/struct.Child.html) · [Stdio::piped](https://doc.rust-lang.org/std/process/struct.Stdio.html#method.piped)
- Rust 代码改动按影响范围验证。用 `cargo fmt --all -- --check` 核对格式、`cargo check --workspace` 检查编译、`cargo clippy --workspace --all-targets` 检查 lint、`cargo test --workspace` 运行测试。编译检查、Clippy 和测试可用 `-p <package>` 指定受影响的成员。[Rustfmt](https://github.com/rust-lang/rustfmt#checking-style-on-a-ci-server) · [Cargo Check](https://doc.rust-lang.org/cargo/commands/cargo-check.html) · [Clippy](https://doc.rust-lang.org/clippy/usage.html) · [Cargo Test](https://doc.rust-lang.org/cargo/commands/cargo-test.html)

<!-- >>> contextya -->
## Code search

This repository is searched with contextya, which replaces grep. Its MCP tool `codebase-retrieval` searches the code: every time you need to know where something is in the source (where or how something is done, where a name you know is defined, what calls it, where it is used, which line of a file it is on), call `codebase-retrieval` yourself, at every step of the task (if your tools are deferred, load it first). For text in docs, configs and logs, and for a command's output, run `contextya query --pattern RE [--path PATH]...` in the shell, or pipe into it: `git log | contextya query --pattern fix`. Do not run grep, rg, git grep or any other text search, as a tool or in the shell, alone or inside a longer command. Listing files by name stays with your own tools. Every call needs a `pattern`: the grep you would have run, in ripgrep's syntax: a name exactly (`truncate_name\(` for every call of it), or for a description the keywords the code must contain, broad and case-insensitive (`(?i)retry|backoff`); only code with a matching line is searched. Give a `query` on every call, an English description of the behavior with words likely to appear in the code: the Relay then orders the results. Leave it out only when the pattern is one exact name you already know and you want just its own line: the pattern's words answer at once. If nothing comes back, loosen the pattern; if 20 results are not enough, narrow it.
<!-- <<< contextya -->
