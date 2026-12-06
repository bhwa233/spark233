# Pane 同步 Worker

Worker 通过公开入口接收已配对 Pane 的加密数据，通过内部入口 `PaneSyncSite` 向 own 站点提供配对和只读查看。每套 Worker、D1 和私有 R2 对应一个同步空间。

## 本地联调

在 spark233 仓库执行以下命令。两个 Worker 进程使用同一个临时状态目录。

为同步 Worker 配置本地 `PAIRING_SECRET`。在 `cloud-sync/.dev.vars` 中设置独立的随机密钥，两个 Wrangler 进程都会读取这份配置。

```powershell
$paneState = Join-Path $env:TEMP 'pane-sync-local'
npx wrangler@4.151.3 d1 migrations apply DB --local --config cloud-sync/wrangler.jsonc --persist-to $paneState
npx wrangler@4.151.3 dev --local --config cloud-sync/wrangler.jsonc --port 8793 --persist-to $paneState
```

在 own 站点仓库执行构建并运行本地 Workers。使用专门的测试密码和签名密钥。

```powershell
pnpm build
$paneState = Join-Path $env:TEMP 'pane-sync-local'
pnpm exec wrangler dev --local --config dist/server/wrangler.json --config "<spark233-repository>/cloud-sync/wrangler.jsonc" --config data-service/wrangler.jsonc --port 3014 --persist-to $paneState --var EDIT_CODE:<测试密码> --var SESSION_SECRET:<独立测试签名密钥> --var PANE_SYNC_ENDPOINT:http://127.0.0.1:8793
```

登录 `http://127.0.0.1:3014/pane` 后生成配对码。在 Pane 设置的「站点地址」中填写 `http://127.0.0.1:3014` 并配对，站点向 `POST /api/pane/redeem` 返回同步 Worker 地址 `endpoint`。

## 部署参数

- 预览使用 `pane-sync`、`pane-sync-images`。生产使用 `pane-sync-production`、`pane-sync-images-production`。在对应环境创建独立 D1 和私有 R2，并将真实 D1 ID 写入 Wrangler 配置。
- 先确认对应环境已应用 D1 迁移，再依次部署同步 Worker、own 网站、Windows 客户端。网站绑定 `PANE_SYNC` 指向相同环境的 `PaneSyncSite`。
- 站点通过 `PANE_SYNC_ENDPOINT` 配置同一环境同步 Worker 的公网地址，兑换配对码时返回给 Windows。Windows 默认在 `https://own.bhwa233.com` 兑换，可在设置中改为其他站点；配对后通过返回的地址上传和拉取密文。更换站点需解除配对后重新配对。
- Windows 解除配对时调用 `DELETE /v1/device` 撤销本设备，并删除本机该配对的同步状态。撤销请求失败时仍在本机解除，需在网页「设备与密钥」中手动撤销。
- 使用 `wrangler secret put PAIRING_SECRET --config cloud-sync/wrangler.jsonc --env production` 设置独立的随机密钥，预览环境去掉 `--env production`。每次只保留最新发出的 6 位配对码，10 分钟内可使用一次。输错 5 次后须重新生成，以限制对短码的猜测次数。已配对设备继续使用自己的访问凭据。
- `SYNC_RETENTION_DAYS` 默认 90 天，用于压缩增量日志和清理操作记录。客户端游标早于压缩点时会拉取全量。`ORPHAN_RETENTION_HOURS` 默认 24 小时，用于区分未提交的遗留对象与正常上传。
- own 的密码通过 `EDIT_CODE` 管理。更改后先以新密码登录，再到「Pane → 设备与密钥 → own 改密后更新同步密钥」，用旧密码解封、用当前密码重新包装。现有配对设备持有原内容密钥，可继续同步。
