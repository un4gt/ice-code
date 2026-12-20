# Ice Code Nightly 的 CNB 镜像

[GitHub](https://github.com/un4gt/ice-code/releases) 负责构建和首次发布。[CNB](https://cnb.cool/code-with-magic/ice-code-releases/-/releases) 存放相同版本的说明、安装程序、更新包、服务端文件和校验清单。同步只调用 [CNB Releases API](https://api.cnb.cool/)，不会复制 GitHub 的源码或提交历史。

## 首次启用

1. 在 CNB 仓库网页上创建 `README.md`，提交到 `main`。已有 `main` 提交时跳过这步。CNB 为版本创建标签时需要一个本仓库的提交。
2. 为该仓库创建有 `repo-release:rw` 权限的 CNB 访问令牌，限制令牌和仓库的写入权限。保持发布附件公开可读。
3. 在 [GitHub Actions Secrets](https://github.com/un4gt/ice-code/settings/secrets/actions) 新建仓库密钥 `CNB_RELEASE_TOKEN`，值填 CNB 令牌。不要放入客户端、仓库变量、远程 URL 或 Git 配置。
4. 从官方仓库运行 Nightly Release。GitHub 先发布，随后 `Mirror published release to CNB` 下载该标签的附件并核对 `SHA256SUMS`。未配置密钥时，构建和更新都只使用 GitHub。已有旧客户端需要先升级到包含镜像配置的构建。

首次提交直接用 CNB 网页即可，GitHub 的提交署名不受影响。如果以后单独克隆了发布仓库，在它的工作目录里设置本地署名即可。

```powershell
git config --local user.name "你的 CNB 显示名"
git config --local user.email "你的 CNB 提交邮箱"
git config --show-origin --get user.email
```

`--local` 影响整个本地仓库里的提交。若同一个克隆关联两个远端，推送时不会按远端重新署名。同步任务使用 API 令牌，不依赖上述两项。

## 更新与验证

- 新版本先上传至同名版本标签。确认附件和大小后，才更新 `ice-nightly` 标签下的两个 Velopack 清单。公开客户端无需访问需要令牌的 CNB 版本列表。补传旧版本不会将渠道退回旧版。
- Windows 读取系统国家或地区，Linux 按 `LC_ALL`、`LC_ADDRESS`、`LANG` 的顺序读取首个非空值。地区为 `CN` 的 Desktop Nightly 优先使用 CNB，不调用 IP 定位。可以在进程启动前设置 `ICE_UPDATE_SOURCE=github` 或 `ICE_UPDATE_SOURCE=cnb` 覆盖地区选择。Stable 保留 GitHub。
- 客户端从选中的清单取得版本、包名、大小和 SHA-256。CNB 清单读取失败时改查 GitHub。下载错误或校验失败时，客户端从 GitHub 重试同一版本，仍须通过原清单校验。CNB 清单属于受信任的发布数据，哈希能检测损坏，无法防御拥有写权限的人同时替换清单和安装包。
- 同步失败时可以单独重跑失败任务。同步恢复前，内容有效但落后的 CNB 清单可能仍指向上一版。需要立即检查时可临时指定 GitHub。
- 独立 Linux 服务端没有自动更新器。运行对应版本的 `ice-server-installer.sh` 时，可用已有的 `ICE_SERVER_DOWNLOAD_BASE` 指定 `https://cnb.cool/code-with-magic/ice-code-releases/-/releases/download/<完整版本标签>`。

首次同步后，可在未登录的环境下检查 [Windows 清单](https://cnb.cool/code-with-magic/ice-code-releases/-/releases/download/ice-nightly/releases.win.json) 和 [Linux 清单](https://cnb.cool/code-with-magic/ice-code-releases/-/releases/download/ice-nightly/releases.linux.json)。两份清单中的 `Version` 应与 GitHub 标签去掉开头的 `v` 后一致，`FileName` 和 `SHA256` 应与该版本的 `SHA256SUMS` 一致。
