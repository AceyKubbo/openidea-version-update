# 上架注册表条目（提交到 l0ng-ai/openidea-plugins）

本目录存放要提交到 OpenIdea 社区插件注册仓库 `l0ng-ai/openidea-plugins` 的两个文件。
把它们复制到该仓库的对应路径后发起 PR：

- `registry/publishers/kubbo.toml` → 注册仓库 `publishers/kubbo.toml`
- `registry/plugins/kubbo.version-bump.toml` → 注册仓库 `plugins/kubbo.version-bump.toml`

`sha256` 是 Release 上 `kubbo.version-bump-0.7.0.oiplugin` 的摘要；后续发新版时只需在
`plugins/kubbo.version-bump.toml` 追加一个 `[[versions]]` 表，不要删除旧版本。

签名私钥 `kubbo.key` 不入库（已在 `.gitignore`），只以仓库 Secret
`OPENIDEA_PUBLISHER_KEY` 供 CI 签名使用。
