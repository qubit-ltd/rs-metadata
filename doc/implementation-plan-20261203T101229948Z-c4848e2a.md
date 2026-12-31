# rs-metadata 第二轮改进实施计划

本文件是后续实施与验收的唯一依据。评审基线为 `rs-metadata/dev-starfish@7e2ebf4f0d39f01f5b0f04579ede701a35203b90`。已核对本轮校验台账及当前会话最新的范围要求。用户未限定开放项范围，实施下列五项。

## 范围与持续约束

- 本轮计划仅修改 `rs-metadata`。 `rs-json`、`rs-datatype`、`rs-value` 是验证输入，`rs-task` 是已知下游参考。本轮的来源身份项通过本仓文档及独立消费者回归处理，未纳入 `rs-task` 实际迁移。若用户另外明确采纳下游迁移，才允许改其相应解析根、锁文件和 CI 源码准备。保持相对路径、适用的版本约束、feature 和依赖别名。
- 台账的既有十二项关闭结论作为回归约束。只有新失败证据才重开相应 ID。 `STYLE-AUTHORITY-DIGEST` 保持延期，待上游 Analyzer 支持完整规范摘要后再核查。排除公共 registry 安装、发布验收、无关风格整理与依赖升级。
- 实施前核对已有工作树改动。本轮评审时 `.infra/bootstrap-source.json` 和 `.infra/ci/local-path-dependencies.tsv` 有一组匹配的未提交调整。保留用户改动并独立记录来源。只有本轮有必要采用的依赖 pin 或 CI 调整才纳入候选。修改受管 TSV 时同步其摘要并保留其余校验项。
- 允许为修复测试失败、`ci-check.sh` 错误或覆盖率不足进行与门禁相关的最小源码、测试及配置修改，包括有证据的基线问题。记录根因、范围与复验结果。保持仓库规则和现有门槛。实施阶段的暂存、提交及推送依届时明确授权执行。
- 所有 Cargo 命令和子进程均使用 `CARGO_TARGET_DIR=/data/cargo/target/paseo/c4848e2a-5157-487d-88ab-f53abcc91c77`。委派时在执行环境设置同一值。目录由流程插件清理。

## 调度与文件边界

| 任务 | 前置 | 写入范围 | 局部验证和审查 |
| --- | --- | --- | --- |
| A · 依赖基线 | 无 | 根 `Cargo.toml` 的两个 dev 约束及确有必要的锁变化 | 固定策略检查，立即审查 |
| B · 源码消费者 | 无 | `.infra/tests/json-source-consumer/`、项目 hook 及其 mock、涉及路由的维护说明、双语指南源码接入段 | 锁定解析和公开错误互操作，立即审查 |
| C · Rustdoc | 无 | `src/filter/filter_expression_builder.rs` 的四处文档 | 两个原失败 feature 的严格文档构建 |
| D · 诊断坐标 | B 的指南改动可合并后 | 两份指南的错误诊断段及必要的现有错误回归 | 公开解码入口 focused 用例 |
| E · writer 示例 | D 的指南改动可合并后 | 两份指南的有界编码示例 | 本机运行两段示例与六入口回归 |
| F · 集成验收 | A、B、C、D、E | 固定候选及验收记录 | 完整本机门禁，立即审查 |

A、B、C 的计划写入集合独立。D、E 按同一双语文件的写入顺序合并，避免覆盖。各任务共享同一 Cargo target，可能争用该资源的重型验证串行，由 F 汇总全量门禁。

```mermaid
flowchart TD
    A[依赖基线] --> F[集成验收]
    B[源码消费者] --> D[诊断坐标]
    C[Rustdoc] --> F
    D --> E[writer 示例]
    E --> F
```

## A · CI-DEPENDENCY-BASELINE

- [ ] 核对根 `Cargo.toml:64,66` 与 `.infra/dependency/policy/current.toml` 指定的 `.infra/dependency/policy/baselines/v2026.11.30.txt:15,120`。评审用提交 pin `rs-infra-dependency@935de10db7d4471379a19cf14b436e8ca00062bd` 的本机工具复现两个 `DP202`，退出 2。
- [ ] 将开发依赖 `time`、`bigdecimal` 分别对齐到 `^0.3.41` 和 `^0.4.9`，保留现有 features、默认 feature 配置等声明。当前锁的 `0.3.55` 和 `0.4.11` 已满足约束，优先保留锁定结果。
- [ ] **关闭条件**。固定候选上的 `.infra/bin/dependency-update.sh --check`，或等价固定版本策略工具的本机检查退出 0。两项 `DP202` 消失，保留适用 feature 的锁定测试。已知远端失败记录为 [作业 144165170660](https://github.com/qubit-ltd/rs-metadata/actions/runs/47081162740/job/144165170660)。

## B · META-JSON-SOURCE-IDENTITY

- [ ] 对照根 `Cargo.toml:57,93–94` 和 `src/metadata_wire_decode_error.rs` 的 `Syntax`、`Decode`、`From<JsonDecodeError<_>>` 与 `Error::source`。在临时独立消费者保留直接引用 `qubit-json` 的最小复现。对同一候选按是否有消费根 patch 对照来源图和 `From` 编译结果，记录已复现的双来源及单来源修复。依赖使用固定 checkout 和本机已有缓存。
- [ ] 在 `.infra/tests/json-source-consumer/` 建立一个独立 Cargo 根，将 `qubit-metadata` 以 `^0.10`、相对路径 `../../..` 和 `json` feature 引入，直接声明适用的 `qubit-json ^0.12`，并在该消费根将 `qubit-json` patch 到 `../../../../rs-json`。锁定这个 fixture。样本用直接导入的共享错误类型执行公开 `From`，匹配 `Syntax`、`Decode` 的载荷类型，验证 `Decode` 的来源链可下转为同一依赖身份。可通过词法错误和无效 UTF-8 取得两类错误。仅引入该样本所需依赖。
- [ ] 将 `cargo run --locked --manifest-path` 的 fixture 命令接入 `.infra/project-ci-check.local.sh`，放在现有消费者、Clippy 与 benchmark 之后。同步 `.infra/tests/project-ci-check-tests.sh` 的调用总数、最后一个命令和失败断言，并更新 `.infra/release-check.md` 的项目 hook 说明。维持前 21 个调用的顺序、原有故障短路和独立发布路由。
- [ ] 在两份 `doc/user_guide*.md` 添一段独立的源码候选接入说明。给出同级 checkout 布局、消费根相对 patch、锁同步及 `cargo metadata` 核对方法。解释两个同版本包源的类型不互通，已采用路径版的调用方使用同一来源即可保持公开签名和错误处理。记录 `rs-task` 主清单与七个独立 fixture 的已知影响，当前旧 pin 无需调整。
- [ ] **关闭条件**。在固定源码候选上，fixture 的 `cargo metadata --locked --format-version 1` 仅返回一个 `qubit-json` 包 ID，实际包路径与 `rs-json` 的登记 SHA 一致。其锁定运行验证 `From`、`Syntax`、`Decode` 与 source downcast。真实 hook 可运行该 fixture，mock 通过，原门禁保留。另行采纳下游迁移时，才在纳入的根核对锁和源码准备，并按依赖先于使用方的顺序交付。

## C · META-FILTER-RUSTDOC-FEATURE-LINK

- [ ] 修改 `src/filter/filter_expression_builder.rs:139,171,203,235` 对应的 `lt`、`le`、`gt`、`ge`，把无条件链接换成可读的纯文本 API 名，注明 `MetadataFilterBuilder::build_checked` 需要 `schema`。对照 `src/filter/metadata_filter_builder.rs:130–132` 的实际条件，保持范围匹配语义。
- [ ] **关闭条件**。设 `RUSTDOCFLAGS='-D warnings'`，在本机执行 `cargo doc --locked --no-deps --no-default-features --features <组合>`，覆盖 `filter`、`json,filter`、`schema`，另跑相同选项的 `--all-features` 版本。四处链接诊断消失，原有 Rustdoc 说明可读。

## D · META-ADMISSION-COORDINATES-DOC

- [ ] 对齐 `doc/user_guide.md:980`、`doc/user_guide.zh_CN.md:856–857` 与实际错误语义。写明 scanner 坐标属于词法错误，适用物化错误可保留位置，其他接纳失败的行列可能为空。保留已接纳树上目标 seed 的位置限制，以及 Metadata 的 collection 转 scalar 归为 `InvalidJson`。
- [ ] **关闭条件**。以 `tests/metadata_wire_decode_error_tests.rs`、`tests/metadata_wire_limits_tests.rs` 的现有样本或最小补测核对公开入口。至少覆盖词法错误 `{,`、字节 `[b' ', 0xff]` 的早期 `Decode(InvalidUtf8)` 行列均无、目标 seed 失败及 collection 转换。两份指南与实测一致，保持原有错误变体和分类。

## E · META-WRITER-FLUSH-EXAMPLE

- [ ] 在 `doc/user_guide.md:773–803`、`doc/user_guide.zh_CN.md:688–714` 的两段示例，用 `BufWriter::new(File::create(path)?)` 构造 writer。向编码方法传 `&mut writer`，编码成功后显式 `writer.flush()?`。保留文件创建或截断、写入和后续 flush 的错误边界及持久化说明。
- [ ] **关闭条件**。从双语指南提取修改后的两段代码，用固定候选的本机消费者编译运行，在临时输出路径写入并回读。 `cargo test --locked --all-features --test metadata_writer_tests` 中的六入口受控 flush 回归及既有 writer 用例均通过。

## F · 候选、验收与交付

1. **固定源码输入**。开始验收时登记待交付候选的提交 SHA 或固定树差异，并把可变的路径依赖变成已登记的固定提交工作副本。未发布的路径依赖取验收开始时约定开发分支的最新提交。记录 `rs-json`、`rs-datatype`、`rs-value` 的仓库、分支、SHA 和包目录，并保存主、fuzz、新消费者 manifest 的 locked `cargo metadata` 解析结果。评审时相邻目录参考值分别为 `dev-starfish@bdc078de063a1ab1a80c139e29798911571967fd`、`dev-starfish@355907f2ac2fddb2550f738128421d945f7d976a`、`dev-starfish@ccfda7497d850bb2d214cf5ca6c1009c614640bd`。这些值是评审证据，验收时按实际冻结输入登记。普通 CI 的提交 pin 与实测源码若不同，单独记录并核对两条解析路径。
2. **运行本机普通门禁**。按五项先做 focused 验证。随后运行 `./update-infra.sh --check`、本机依赖策略检查及 `.infra/bin/ci-check.sh` 的适用门禁。保留配置里的 12 组 feature test/Clippy、全 feature 测试及全目标 Clippy、严格 Rustdoc、格式和风格、项目 hook、文档消费者、release profile build、native fuzz 和现有审核要求。核对覆盖率门槛，保留行 90%、函数 95%、区域 85% 及仓库现有豁免配置。禁止减弱门禁。验收覆盖最终纳入的源码、测试、pins、锁文件、CI 和对齐文件。
3. **遵守平台和仓库边界**。本机只运行当前平台适用的 feature 测试和原生门禁。对本机无法执行的其他平台专属用例或原生检查，记录平台、用例、原因及使用对应原生 runner 的后续方式，结果不列为本轮验收条件。交叉编译仅作为编译证据。未修改仓库的兼容性、CI、覆盖率默认可选，未运行或失败均如实记录。用户明确要求、仓库强制门禁或本轮明确承诺的跨仓检查按其实际范围验收。若实施另有明确批准的跨仓变更，先验证和交付改动的依赖，再验证和交付使用方。
4. **保持普通与发布验证分流**。普通验收使用固定源码候选，保留独立发布入口。如发现误绑的发布专用步骤，移回发布流程。仅明确授权的发布任务执行公共 registry 安装验证和发布前置检查。
5. **记录结果和重验范围**。报告逐项关闭证据、实际候选和依赖 SHA、包目录及命令结果。记录公开 API 与 wire 兼容性，包括消费根依赖来源统一所需的配置。未纳入交付的仓库只报告已知使用和影响。只有本轮交付源码或纳入交付的依赖输入变化才重跑受影响检查，其他 Agent 的提交和依赖分支推进不触发重验。
6. **交接远端观察**。已有终态如实记录，失败附对应提交、作业及后续处理。没有终态时记录候选提交、已有链接和当前状态，交接后续跟踪。普通完成以本机证据为准，不等待 GitHub CI，也不将其完成或通过设为门槛。仅用户指定的远程硬门禁或适用的强制合并保护按其范围执行。
