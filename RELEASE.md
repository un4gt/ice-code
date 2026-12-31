# ICE Code 发布

GitHub Actions 为 Windows x64（MSVC）和 Linux x86-64（glibc 2.35 及以上）发布 Desktop（内置同版本 `ice` CLI）以及 Linux 独立 `ice-server`。CI 与发版职责分离，所有发布产物统一使用 `[profile.desktop-packaging]`（`opt-level = "z"`、`lto = "thin"`、`codegen-units = 1`、`panic = "abort"`、`strip = "symbols"`）编译，并配合 `sccache`（Windows 使用 Rust 自带 `rust-lld.exe` 与静态 CRT）。

Linux 发布任务在 Ubuntu 24.04 运行器上启动 Ubuntu 22.04 容器，在容器内编译、打包并运行冒烟测试。`scripts/ci/check_glibc.py` 用 `readelf` 检查 Desktop、CLI、语法动态库、Windows 随附的 WSL 服务端和独立服务端。任何产物引用高于 `GLIBC_2.35` 的符号（包括弱引用）都会中止发布。在较新发行版上直接运行 Cargo 构建时，产物可能依赖本机较新的 glibc。

- **Test（`.github/workflows/test.yml`）**：在 PR、`main` 分支推送或手动触发时运行双平台工作区测试。
- **Lint（`.github/workflows/lint.yml`）**：在 PR、`main` 分支推送或手动触发时并行运行格式检查（`Format`）、依赖禁令（`Dependency bans`）与双平台 `Clippy`。
- **Nightly Release（`.github/workflows/release.yml`）** 从 `un4gt/ice-code-web` 构建 Web 资源，统一编译双平台程序，使用 Velopack 打包 Windows 和 Linux AppImage，使用 nFPM 生成 Linux 原生包，同时生成独立 `ice-server` 归档与安装脚本。当前只发布 Nightly。发布流程执行冒烟验证，lint 和单元测试由独立工作流负责。

| 频道 | 触发方式 | GitHub Release |
| --- | --- | --- |
| Nightly | 在 Actions 手动触发 `Nightly Release`（可选勾选 `force` 强制重打已发布提交） | 标签与标题均为 `v<workspace.version>-nightly.YYYYMMDD.<run_number>.<run_attempt>`，标记为 prerelease |

手动触发使用所选分支或提交，不启用定时任务。工作流在首阶段检查当前提交是否已经发布过 Nightly：若已发布且未勾选 `force`，会直接跳过整轮编译与打包。每次发版在临时检出中写入版本和仓库地址，验证独立 `ice-server` 内嵌 Web 资源、双平台 Desktop 安装包（含外置 `web-dist/`、`ice serve` 与 15 种语法库加载）后，生成 `ice-server-installer.sh` 与全量 `SHA256SUMS`。所有资产上传到草稿后才公开。

### 核对 Web 版本

先把已验证的 Web 提交推送到 `un4gt/ice-code-web`，再触发 Nightly。将该提交的完整 SHA 填入 `web_ref` 可以复用验收过的版本，保留默认值则使用构建时的 `main`。实际提交号会写入 Actions 运行摘要。

构建前用 `node scripts/sync-web-icons.mjs web-source/apps/web/public` 同步图标。构建后用 `python scripts/ci/web_bundle.py web-source/apps/web/dist --nightly` 检查标题、启动画面、安装名称、图标与编译后的侧栏标识。各平台共用这份 Web 资源，打包后还会通过临时服务验证首页、配对页及浏览器收到的图标和安装清单。

本地打包可通过 `ICE_WEB_DIST` 指向独立 Web 仓库的构建目录。若检查发现旧页面，请重新构建 Web 并指定新目录。仅替换图标会保留旧版脚本。

## 工作区升级与备份

Desktop 和独立 Server 首次打开旧工作区时，会将 `userdata/workspace.json` 一次性导入 `userdata/workspace.sqlite3`。原 JSON 保留在原处，之后只更新 SQLite。回退到使用 JSON 的旧版只能看到迁移前的数据，旧版之后写入的内容也不会自动合并到新库。

备份或迁移工作区前，先完全退出使用该目录的 Desktop 或 Server，再复制整个 `userdata` 目录。运行期间，最近提交的数据可能仍在 `workspace.sqlite3-wal` 中，单独复制主数据库文件可能遗漏这些数据。

## Desktop（含内置 `ice` CLI）

所有 Desktop 版本均附带外部语法动态库（15 种内置语法）、同版本 `ice` CLI 和外置浏览器 Web 前端资源（`web-dist/`）。在 **Settings → About** 可以安装或移除当前用户的 `ice` 命令。运行 `ice-desktop --check-grammars` 可验证语法配置。

- **Windows** 下载并双击 `IceCode-win-Setup.exe` 安装。向导默认使用 `%LocalAppData%\IceCode` 或已有安装位置，可编辑或浏览修改目录。当前用户安装无需提权，支持桌面和开始菜单快捷方式、卸载和应用内更新。命令行支持 `--silent` 与 `--installto <DIR>`。包内随附精简版 Linux `wsl/ice-server` 供 WSL 后端使用。应用内更新使用 `IceCode-<version>-full.nupkg` 与 `releases.win.json`。
- **Linux AppImage** 下载 `IceCode.AppImage`，执行 `chmod +x IceCode.AppImage` 后直接运行。更新使用 `IceCode-<version>-linux-full.nupkg` 与 `releases.linux.json`。

### 应用内静默更新

Windows 安装版和 Linux AppImage 在启动约 15 秒后自动检查，之后每 4 小时检查一次。单次检查包含重定向、读取清单和镜像回退，合计最多 20 秒，其中 CNB 最多占用 8 秒。发现更高版本后，ICE Code 在后台下载完整更新包，由 Velopack 校验大小和 SHA-256。下载有独立的超时限制。检查或下载失败后，可以在侧栏或「设置 → 关于」重试。

更新就绪后，展开的侧栏和「设置 → 关于」提供两种选择。

- **立即重启**　如有本地智能体任务正在运行，ICE Code 会先提示中断风险并等待确认。ICE Code 正常退出后，Velopack 静默替换应用并重新启动。
- **稍后更新**　收起提示，当前会话继续运行。可以通过侧栏更新图标再次打开确认框，也可以在下次正常启动时自动应用更新。已下载的新版等待应用期间，更新频道暂时锁定。

切换频道涉及降级或同版本替换时，需要手动下载并确认重启。Linux 原生安装包由系统包管理器更新。

### Linux 原生安装包

适用于 x86-64、glibc 2.35 及以上和 OpenSSL 3。原生包目前未签名。请从同一次 Release 下载对应文件与 `SHA256SUMS`，在下载目录运行 `sha256sum --check --ignore-missing SHA256SUMS`，确认所选文件显示 `OK`。下表中的文件名需要换成实际下载的文件名。

| 系统 | 包格式 | 安装或升级 | 卸载 |
| --- | --- | --- | --- |
| Ubuntu 22.04+、Debian 12+ | DEB | `sudo apt install ./ice-code_版本_amd64.deb` | `sudo apt remove ice-code` |
| Fedora 等兼容系统 | RPM | `sudo dnf install ./ice-code-版本.x86_64.rpm` | `sudo dnf remove ice-code` |
| Arch Linux 及兼容系统 | pacman | `sudo pacman -U ./ice-code-版本-x86_64.pkg.tar.zst` | `sudo pacman -R ice-code` |

安装后从应用菜单打开 **ICE Code**，或执行 `ice-desktop`。程序位于 `/usr/lib/ice-code/`，安装包提供 `/usr/bin/ice-desktop`，保留用户对 `ice` 命令的选择。升级前退出应用，下载同格式新版并再次安装。当前仅分发本地安装包，未配置 APT、DNF 或 pacman 软件源，也未发布到 AUR。卸载保留用户的 `~/.ice` 目录。

`scripts/ci/linux_packages.py` 和 [Velopack 的 Linux 打包流程](https://docs.velopack.io/packaging/operating-systems/linux) 复用同一次编译的产物。构建机使用固定版本、校验 SHA-256 的 [nFPM](https://nfpm.goreleaser.com/docs/configuration/)。DEB 和 RPM 的 Nightly 修订号为 `0.nightly.日期.运行号.重试号`，Arch 将 `nightly.日期.运行号.重试号` 紧接在基础版本后并保留数字修订号。三种格式都将同版本的正式版排在 Nightly 之后。

发布前逐包读取包名、版本和架构，解包验证桌面入口、图标、语法库与 CLI 的 Web 服务。原生包随版本一起发布并计入 `SHA256SUMS`。启用 CNB 时同步到对应版本，`ice-nightly` 仅发布 Velopack 更新索引。

## Linux 独立 Server（`ice-server`）

用于在无桌面环境的 Linux x86-64 服务器或容器中独立部署 `ice-server`（单二进制内嵌完整 Web 前端，无需额外静态目录）：

- **一键安装脚本**：下载并运行目标 Release 的 `ice-server-installer.sh`（自动下载 `ice-server-x86_64-unknown-linux-gnu.tar.gz` 并核对 `SHA256SUMS`，默认安装至 `~/.local/bin/ice-server`，可通过 `ICE_SERVER_INSTALL_DIR` 自定义目录）：
  ```sh
  curl -fsSL https://github.com/<owner>/<repo>/releases/download/<tag>/ice-server-installer.sh | sh
  ```
- **手动解压**：下载 `ice-server-x86_64-unknown-linux-gnu.tar.gz`，按 `SHA256SUMS` 校验后解压使用。升级前请先停止正在运行的 `ice-server` 进程。

CI 使用 `GITHUB_REPOSITORY` 设置编译时的 `ICE_RELEASE_REPOSITORY`。发布成功后，工作流会自动清理本次运行的临时产物 `windows-stage`、`windows-resources`、`release-linux` 和 `release-windows`。发布失败时，这些产物保留 1 天供排障使用。
