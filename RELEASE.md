# Ice Code 发布

GitHub Actions 为 Windows x64（MSVC）和 Linux x86-64（glibc 2.35 及以上）发布 Desktop（内置同版本 `ice` CLI）以及 Linux 独立 `ice-server`。CI 与发版职责分离，所有发布产物统一使用 `[profile.desktop-packaging]`（`opt-level = "z"`、`lto = "thin"`、`codegen-units = 1`、`panic = "abort"`、`strip = "symbols"`）编译，并配合 `sccache`（Windows 使用 Rust 自带 `rust-lld.exe` 与静态 CRT）。

Linux 发布任务在 Ubuntu 24.04 运行器上启动 Ubuntu 22.04 容器，在容器内编译、打包并运行冒烟测试。`scripts/ci/check_glibc.py` 用 `readelf` 检查 Desktop、CLI、语法动态库、Windows 随附的 WSL 服务端和独立服务端。任何产物引用高于 `GLIBC_2.35` 的符号（包括弱引用）都会中止发布。在较新发行版上直接运行 Cargo 构建时，产物可能依赖本机较新的 glibc。

- **Test（`.github/workflows/test.yml`）**：在 PR、`main` 分支推送或手动触发时运行双平台工作区测试。
- **Lint（`.github/workflows/lint.yml`）**：在 PR、`main` 分支推送或手动触发时并行运行格式检查（`Format`）、依赖禁令（`Dependency bans`）与双平台 `Clippy`。
- **Nightly Release（`.github/workflows/release.yml`）**：当前阶段仅发布 Nightly 预发布版本，暂不发布 Stable。发版流程负责从 `un4gt/ice-code-web` 构建 Web 资源、双平台统一编译与 Velopack 打包、生成 Linux 独立 `ice-server` 归档与安装脚本，并对所有产物执行端到端冒烟验证，不执行任何 lint 或单元测试。

| 频道 | 触发方式 | GitHub Release |
| --- | --- | --- |
| Nightly | 在 Actions 手动触发 `Nightly Release`（可选勾选 `force` 强制重打已发布提交） | 标签与标题均为 `v<workspace.version>-nightly.YYYYMMDD.<run_number>.<run_attempt>`，标记为 prerelease |

手动触发使用所选分支或提交，不启用定时任务。工作流在首阶段检查当前提交是否已经发布过 Nightly：若已发布且未勾选 `force`，会直接跳过整轮编译与打包。每次发版在临时检出中写入版本和仓库地址，验证独立 `ice-server` 内嵌 Web 资源、双平台 Desktop 安装包（含外置 `web-dist/`、`ice serve` 与 15 种语法库加载）后，生成 `ice-server-installer.sh` 与全量 `SHA256SUMS`。所有资产上传到草稿后才公开。

## 工作区升级与备份

Desktop 和独立 Server 首次打开旧工作区时，会将 `userdata/workspace.json` 一次性导入 `userdata/workspace.sqlite3`。原 JSON 保留在原处，之后只更新 SQLite。回退到使用 JSON 的旧版只能看到迁移前的数据，旧版之后写入的内容也不会自动合并到新库。

备份或迁移工作区前，先完全退出使用该目录的 Desktop 或 Server，再复制整个 `userdata` 目录。运行期间，最近提交的数据可能仍在 `workspace.sqlite3-wal` 中，单独复制主数据库文件可能遗漏这些数据。

## Desktop（含内置 `ice` CLI）

Desktop 使用 **Velopack** 打包并内置增量自更新，随包附带外部语法动态库（15 种内置语法）、无重复内嵌前端的同版本 `ice` CLI 以及外置浏览器 Web 前端资产（`web-dist/`）：

- **Windows**：下载并双击 `IceCode-win-Setup.exe` 安装（默认安装至当前用户目录 `%LocalAppData%\IceCode` 或自动回填已有安装位置，安装向导支持直接编辑或浏览修改目录，无需提权即可保留桌面/开始菜单快捷方式、卸载入口与应用内增量自更新；命令行同样支持 `--silent` 与 `--installto <DIR>`；包内随附精简版 Linux `wsl/ice-server` 供 WSL 后端使用）。更新元数据仅发布 `IceCode-<version>-full.nupkg` 与 `releases.win.json`（不冗余发布 Portable 压缩包与旧版 Squirrel `RELEASES`）。
- **Linux**：下载 `IceCode.AppImage`，赋予执行权限后直接运行；更新元数据为 `IceCode-<version>-linux-full.nupkg` 与 `releases.linux.json`。

可在 **Settings → About** 中一键安装/移除 `ice` 命令行工具，或在应用内检查与下载 Velopack 更新（启动约 15 秒后自动检查，之后每 4 小时检查一次；确认重启后由 Velopack 完成原子替换并自动重启）。`ice-desktop --check-grammars` 可验证全部 15 种语法配置。

## Linux 独立 Server（`ice-server`）

用于在无桌面环境的 Linux x86-64 服务器或容器中独立部署 `ice-server`（单二进制内嵌完整 Web 前端，无需额外静态目录）：

- **一键安装脚本**：下载并运行目标 Release 的 `ice-server-installer.sh`（自动下载 `ice-server-x86_64-unknown-linux-gnu.tar.gz` 并核对 `SHA256SUMS`，默认安装至 `~/.local/bin/ice-server`，可通过 `ICE_SERVER_INSTALL_DIR` 自定义目录）：
  ```sh
  curl -fsSL https://github.com/<owner>/<repo>/releases/download/<tag>/ice-server-installer.sh | sh
  ```
- **手动解压**：下载 `ice-server-x86_64-unknown-linux-gnu.tar.gz`，按 `SHA256SUMS` 校验后解压使用。升级前请先停止正在运行的 `ice-server` 进程。

CI 使用 `GITHUB_REPOSITORY` 设置编译时的 `ICE_RELEASE_REPOSITORY`。发布成功后，工作流会自动清理本次运行的临时产物 `windows-stage`、`release-linux` 和 `release-windows`。发布失败时，这些产物保留 1 天供排障使用。
