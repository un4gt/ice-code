# ICE Code Nightly 的 CNB 镜像

[GitHub](https://github.com/un4gt/ice-code/releases) 负责构建和首次发布。发布成功后，`notify-cnb` 调用一次 [StartBuild](https://api.cnb.cool/#/operations/StartBuild)，把完整标签作为 `ICE_RELEASE_TAG` 传给 [CNB](https://cnb.cool/code-with-magic/ice-code-releases/-/releases)。GitHub 收到构建号就结束任务。CNB 负责下载、校验和上传附件，保留同版本的发布说明。没有定时轮询，也不复制源码或提交历史。

## 配置 GitHub 只读令牌

CNB 的共享出口可能耗尽 GitHub 匿名 API 配额。镜像使用 `ICE_GITHUB_READ_TOKEN` 查询指定标签和最新 Nightly，附件优先走公开下载地址。令牌不会随重定向发送，也不会用于附件下载、CNB 接口或上传。

1. 创建 [GitHub 细粒度访问令牌](https://github.com/settings/personal-access-tokens/new)，只选 `un4gt/ice-code`，授予 `Contents` 读取权限，设置有效期。镜像无需访问 Web 或 Mobile 仓库。
2. 用 CNB 网页在[密钥仓库](https://cnb.cool/code-with-magic/ice-code-secrets)的 `main` 分支根目录创建 `ice-nightly.yml`。先确认仓库类型为 `Secret`。只在这个文件中替换占位值。

   ```yaml
   allow_slugs: "code-with-magic/ice-code-releases"
   allow_branches: "main"
   allow_events: "api_trigger_ice_nightly"
   ICE_GITHUB_READ_TOKEN: "替换为 GitHub 只读令牌"
   ```

3. 确认[引用范围](https://docs.cnb.cool/zh/build/file-reference.html)只包含上述仓库、分支和事件。保护发布仓库的 `main` 分支，公开的 `.cnb.yml` 只引用密钥文件地址。轮换令牌时只更新密钥文件。

## 首次启用

1. 把 [单文件配置](../packaging/cnb/.cnb.yml) 复制到 [CNB 发布仓库](https://cnb.cool/code-with-magic/ice-code-releases) 的 `main` 分支根目录，文件名为 `.cnb.yml`。提交文件不会触发同步。只有 `api_trigger_ice_nightly` 事件会执行。以后修改此模板时也要同步到 CNB。
2. 已有仓库密钥 `CNB_RELEASE_TOKEN` 时，只要令牌有效、有 `repo-cnb-trigger:rw` 权限，且持有人在发布仓库有开发者或更高权限，就可以直接沿用，无需改名。CNB 用平台注入的[临时令牌](https://docs.cnb.cool/zh/build/build-in-env.html#cnb_token)写入 Release。保持发布附件公开可读。
3. 如需单独配置触发凭据，创建仅限该仓库且有 `repo-cnb-trigger:rw` 权限的访问令牌，在 [GitHub Actions Secrets](https://github.com/un4gt/ice-code/settings/secrets/actions) 保存为仓库密钥 `CNB_TRIGGER_TOKEN`。工作流优先使用该密钥，仅在其为空时选用 `CNB_RELEASE_TOKEN`。两者都为空时只发布 GitHub 版本，客户端也只使用 GitHub。
4. 从包含[通知任务](../.github/workflows/release.yml)的分支运行 Nightly Release。检查 GitHub 任务中的构建号和 [CNB 构建日志](https://cnb.cool/code-with-magic/ice-code-releases/-/build/logs)。GitHub 任务成功只表示通知已受理。若出现 HTTP 401 或 403，检查令牌有效期、触发权限和仓库角色，修正后仅重跑 `notify-cnb`。

首次提交直接用 CNB 网页即可，GitHub 的提交署名不受影响。如果以后单独克隆了发布仓库，在它的工作目录里设置本地署名即可。

```powershell
git config --local user.name "你的 CNB 显示名"
git config --local user.email "你的 CNB 提交邮箱"
git config --show-origin --get user.email
```

`--local` 影响整个本地仓库里的提交。若同一个克隆关联两个远端，推送时不会按远端重新署名。同步任务使用 API 令牌，不依赖上述两项。

## 更新与验证

- 更换令牌或流水线配置后，可用已同步的最新标签再触发一次 `api_trigger_ice_nightly`。确认日志包含 `Using authenticated GitHub release metadata requests.` 和 `Already synchronized. No package downloads.`。密钥文件路径错误或无权引用时应先检查 CNB 的导入错误。变量为空时脚本会告警并使用匿名 API 配额。

- 新版本先上传至同名版本标签。确认附件和大小后，才更新 `ice-nightly` 标签下的两个 Velopack 清单。公开客户端无需访问需要令牌的 CNB 版本列表。补传旧版本不会将渠道退回旧版。
- Windows 读取系统国家或地区，Linux 按 `LC_ALL`、`LC_ADDRESS`、`LANG` 的顺序读取首个非空值。地区为 `CN` 的 Desktop Nightly 优先使用 CNB，不调用 IP 定位。可以在进程启动前设置 `ICE_UPDATE_SOURCE=github` 或 `ICE_UPDATE_SOURCE=cnb` 覆盖地区选择。Stable 保留 GitHub。
- 客户端从选中的清单取得版本、包名、大小和 SHA-256。CNB 清单读取失败时改查 GitHub。下载错误或校验失败时，客户端从 GitHub 重试同一版本，仍须通过原清单校验。CNB 清单属于受信任的发布数据，哈希能检测损坏，无法防御拥有写权限的人同时替换清单和安装包。
- 通知失败时，单独重跑 GitHub 的 `notify-cnb`。收到构建号后若同步失败，在 CNB 构建日志中重跑该次构建。重复通知会核对附件大小、校验文件和清单，已同步的版本不会重复下载大包。同步恢复前，内容有效但落后的 CNB 清单可能仍指向上一版。需要立即检查时可临时指定 GitHub。
- 独立 Linux 服务端没有自动更新器。运行对应版本的 `ice-server-installer.sh` 时，可用已有的 `ICE_SERVER_DOWNLOAD_BASE` 指定 `https://cnb.cool/code-with-magic/ice-code-releases/-/releases/download/<完整版本标签>`。

首次同步后，可在未登录的环境下检查 [Windows 清单](https://cnb.cool/code-with-magic/ice-code-releases/-/releases/download/ice-nightly/releases.win.json) 和 [Linux 清单](https://cnb.cool/code-with-magic/ice-code-releases/-/releases/download/ice-nightly/releases.linux.json)。两份清单中的 `Version` 应与 GitHub 标签去掉开头的 `v` 后一致，`FileName` 和 `SHA256` 应与该版本的 `SHA256SUMS` 一致。
