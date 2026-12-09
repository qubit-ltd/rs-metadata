# qubit-metadata 设计

[English design](design.md) · [中文用户手册](user_guide.zh_CN.md) · [中文 README](../README.zh_CN.md)

本文记录 `qubit-metadata` 0.8 的稳定设计边界，供集成方参考；内容描述长期不变量，
不记录实现过程。

## 目标与非目标

本 crate 提供按 key 排序且带类型的 metadata 容器、可选的 schema/filter 校验，以及严格的 V1
Serde 格式。它不绑定存储 provider，不负责定义 provider 的索引策略，不新增 wire 版本，
也不把诊断格式化承诺为通用保密边界。

## 模块边界

核心 metadata 模块负责按 key 排序的值和类型化读取；schema 模块负责字段声明与校验；filter 模块
负责不可变布尔表达式、匹配选项和接收端限制；wire 模块负责版本化 Serde envelope 与有界
遍历。JSON budget profile 按方向独立配置，解码和编码策略互不替换。

启用 `json` 后，metadata 可以使用有界 JSON 编码；启用 `schema` 后，schema 也提供相同
能力。`json` 和 `filter` 同时启用时，filter 也支持有界编码；这不改变 `schema` 包含
`filter` 的关系。编码器先检查值能否表示以及资源 profile 是否允许，再生成完整的紧凑
JSON 输出。返回 Vec 的 API 会返回该缓冲区；writer API 会先缓冲完整文档再写入，但目标
I/O 出错时仍可能已经写出部分字节。writer API 不会调用 `flush`；调用方可传入 `&mut writer`
保留所有权，再自行决定是否刷新并处理独立的刷新错误，或采用应用自己的持久化策略。因此编码
方法成功只表示写入调用成功。Filter 接收端限制是瞬态策略，不会序列化。持久化、
事务、传输、重试和补偿由应用负责。只有在编码 API 显式接收 `limits.json_encode()` 时，
自定义 `MetadataLimits` 编码 profile 才会生效；解码设置不会改变输出预算。

## 核心数据模型

`Metadata` 将字符串 key 映射到 `qubit_value::Value`，迭代和序列化均按 key 排序。`Value::Unset` 是
已存在的、带声明类型但没有具体值的字段。`MetadataSchema` 区分 required 和 optional 字段，
并按具体 `DataType` 校验已存值。`MetadataFilter` 根据 metadata 计算 `FilterExpression`。
接收端 limits 属于运行时策略，用于限制 filter 构造和解码，但不会序列化。
`MetadataFilter` 将其存为 `Transient<FilterLimits>`，因此接收端 limits 既不参与派生的
`PartialEq`，也不会写入 V1。只有两个 filter 均成功解码，且 expression 和匹配选项相等时，才能据此推出它们表示相同的 filter 值。
接收端 limits 仍决定能否接纳，但不参与相等比较；若应用需要比较接收策略，应另行读取并比较 `limits()`。该类型不承诺实现 `Hash`。

`get`、`get_ref`、`get_optional` 和 `get_or` 使用值层的类型契约严格读取，全部返回
`MetadataResult`；可选读取只吸收缺失，不隐藏类型不匹配。借用读取不克隆载荷。
`convert`、`convert_with`、`convert_optional_with` 和 `convert_or_with` 显式请求转换，
后几种方法接收策略与限额。默认值复用 `IntoValueDefault`。Rust 会在方法调用前求值参数表达式；只有允许且需要回退时，才调用默认值适配器。例如，`metadata.get_or::<String>("tenant", expensive_default())` 会在调用前执行 `expensive_default()`，无论是否需要回退。传入借用字符串时，只有转换为 owned `String` 的适配工作会延迟到允许且需要回退时执行。若要延迟自定义计算，应将计算放入 `IntoValueDefault` 适配器；这里不表示可以直接传入 `FnOnce` 闭包。
删除旧 `try_get*` 别名和 `get_str`。

Metadata 负责类型化业务属性、schema 校验和条件匹配；配置源组合、作用域、插值和业务结构体
反序列化属于 `rs-config`。特别是 `Config::get` 会转换，`Metadata::get` 要求精确存储类型。

## V1 线协议与版本策略

metadata、schema 和 filter 使用严格的 V1 envelope。未知字段、畸形节点和不支持的版本都会
被拒绝。Filter limits 是接收端的瞬态策略，不会序列化。有界 decoder 将不支持版本报告为
`UnsupportedVersion`；schema envelope 的泛型 Serde 解码拒绝位置式序列，要求规范四字段对象；
现有对象输出和 V1 版本保持不变。schema `fields` map 的每个值也必须是仅含 `data_type` 和
`required` 的对象，拒绝位置式字段数组。若已存 schema envelope 或字段使用位置数组，不要假定某个旧版本
支持这种表示。先用实际保存的样本验证选定的旧 reader，再由它输出规范对象，交给当前候选读取；新 decoder
不提供数组回退。泛型 Serde 解码仍使用普通
deserializer 错误通道。
filter 的 `options` 同样要求恰含 `numeric_comparison_policy` 的对象；V1 envelope decoder
和直接的 `FilterMatchOptions` 反序列化都会拒绝位置数组。仓库内测试、文档及检索到的下游调用方
均未依赖位置式 options。若调用方存储了这类数组，应先用实际样本验证选定的旧 reader，再重编码为规范对象，
例如 `{"numeric_comparison_policy":"exact"}`（或对应策略），然后交给当前候选读取。序列化后的 V1 输出和
wire 版本不变。

## 资源与信任边界

完整的不可信 JSON 输入应使用带 `MetadataLimits` 的 slice decoder。输入字节预算在解析前检查；
随后由共享 JSON session 统计通用结构和 payload，再由 metadata、schema 或 filter seed 统计领域资源。
默认 profile 包含 byte、depth、node、sequence/map、string/key/number/payload 以及领域限制。
内存中的 metadata 本身不设这些 wire 上限；V1 wire map 会执行规范的条目数和 key 长度限制。

Metadata、Schema 和 Filter slice decoder 共用一个接纳阶段：首先尝试在共享 JSON limits 下物化完整的
唯一键源树。成功后，版本分派发生在完整输入通过共享语法、重复键和预算检查之后。合法的未知版本会在
解释主体前归类为 `UnsupportedVersion`；V1 则继续交给 metadata、schema 或 filter seed，在源树物化之后
执行相应的领域限制。因此，领域限制无法阻止源树物化。

如果源树物化失败，接纳阶段会创建独立 decoder session，在原输入上用同一组 limits 和忽略主体值的版本
seed 重查。该 seed 仍会检查完整语法、重复键和共享预算。重查发现语法或预算错误时优先返回；若重查通过，
则保留最初的物化错误。这项额外接纳扫描仅用于物化错误路径；其他类型的首阶段错误直接返回。成功接纳后，
版本 seed 和 V1 seed 各自只消费一次缓存树。seed 反序列化失败返回捕获的共享 `Decode` 错误；领域和 filter
失败则返回该次处理捕获的结构化信息，不会重新扫描原 JSON。这类目标 seed 错误没有原始源位置，因此共享错误
的 line 和 column 不可用。语法、重复键和共享预算错误仍在接纳阶段、版本分类和 V1 领域检查之前处理。

`MetadataLimitsBuilder::build` 和 `MetadataLimits::validate` 返回
`MetadataResult`；无效配置由
`MetadataError::InvalidMetadataLimit { kind, value, maximum }` 表示。
类别为 `MetadataEntries`、`SchemaFields` 或 `KeyBytes`；`value` 是请求的限制值，
`maximum` 是对应的 V1 协议上限。零值和上限值本身均合法。调用方可直接匹配这些字段，
无需解析诊断文本。显式声明返回 `serde_json::Error` 或依赖转换为该类型的代码会遇到
Rust 源码兼容性变更：应返回 `MetadataResult`，或使用可通过 `?` 接收 `MetadataError`
的外层错误类型。包装为 `MetadataWireDecodeError::InvalidLimits` 时，source 链保留原始
`MetadataError`，可通过 downcast 获取。该配置错误变更不会改变 V1 wire 格式或序列化值。

### 专用 metadata JSON helper

专用 metadata slice decoder 先执行上述共享接纳阶段，再做版本分派，并将 metadata wire seed 应用于已接纳的
源树，随后才转换成 metadata 领域表示。启用 `serde_json/arbitrary_precision` 时，该路径仍保留原生数字事件。
接纳完成后，目标 seed 失败直接返回捕获的共享 `Decode` 错误，不会重新扫描原输入。这类错误没有原始源位置，
共享错误的 line 和 column 不可用。若 wire payload 已成功物化，但后续无法转换为 scalar metadata 值（例如
collection payload），则在领域转换阶段返回 `InvalidJson`。当前 unique-key decoder 没有额外固定的 127 层容器上限，但仍受配置的通用 JSON 深度预算约束。这些属于实现细节，
不是 API 或性能保证。通用 Serde seed 仍依赖外层 deserializer 提供的事件。

启用 `time` 后，`chrono::NaiveDate`、`chrono::NaiveTime`、`chrono::NaiveDateTime` 和
`chrono::DateTime<Utc>` 分别映射到 `time::Date`、`time::Time`、`time::PrimitiveDateTime` 和
`time::UtcDateTime`，保存在既有的 `Date`、`Time`、`DateTime` 和 `Instant` 变体中。V1 envelope 和变体名不变。
规范小数秒沿用旧 Chrono 格式：能精确表达数值的最短 3、6 或 9 位；整秒不带小数。0.8 初版 writer 会裁掉
末尾零，因此精确短形式仍可读取，并在写出时规范化（`.8` 变为 `.800`）。这不代表 decoder 接受超过 9 位的小数。

当前运行时会拒绝旧闰秒（例如 `12:34:60`）；V1 wire 语法也会拒绝带符号的扩展年份（例如 `+10000-01-01`）。
除非应用定义了保留原意的转换规则，否则这些输入必须保持错误。更早的有缺陷 writer 可能丢掉小数秒前导零，
但生成的短文本也可能是另一个合法的小数，因此不能只按文本推断并修复。持久化数据由应用迁移：通过旧 reader
保留原始载荷，只根据权威原始值或可信修复规则转换；无法恢复原值时继续走旧版读取路径。

专用 filter JSON decoder 首先在共享 JSON 解码预算下扫描并物化完整的唯一键 JSON 源树，然后
由领域 seed 在构造 filter 时检查接收方 AST 和 membership 限制。收紧 `FilterLimits` 不会停止
源树物化，因此应同时配置通用 JSON budget 和领域限制。该物化契约只适用于专用 JSON decoder，
不适用于任意 `serde::Deserialize` deserializer。

## 三值过滤语义

对缺失 key 或 unset 值进行相等、范围和集合比较会得到 unknown。具体值无法比较或数值比较失败时也会
得到 unknown；不同类型的值不会隐式转换，数值类型是否兼容由 `NumericComparisonPolicy` 决定。取反会
保留 unknown，因此 `ne`、否定比较和 `not_in_set` 不能把 unknown 变为匹配。存在性谓词返回确定的布尔值：
没有存储具体值时，`exists` 为 false、`not_exists` 为 true，因此 `exists(...).not()` 为 true。
`matches` 只有在结果明确为 true 时才返回 true。布尔组合遵循确定值优先（`false AND unknown` 为 false，
`true OR unknown` 为 true），其余混合情况保持 unknown。集合按候选逐项比较：相等候选会立即确定结果，即使另有候选不可比；若没有相等候选，只要存在不可比候选，结果就保持 unknown；只有所有候选都确定
不相等时，结果才是确定的未命中。
数值比较策略需要显式配置；近似比较不适合用于排序或分组。

`lt`、`le`、`gt`、`ge` 谓词的构造与 schema 校验是两个阶段。匹配时，数值遵循
`NumericComparisonPolicy`，字符串使用现有字典序，其他类型组合产生 unknown。`build_checked` 会单独检查
已声明字段；`UnknownFilterFieldPolicy::AllowUnchecked` 接受未声明字段时，不会拿该字段的范围操作数做类型校验。

## 错误分类与脱敏

Schema 聚合校验仍通过 `MetadataValidationError::issues()` 保留全部问题。
其 `Debug` 与 `Display` 使用一个累计诊断预算；预算耗尽时输出明确的
`<redaction incomplete>` 标记，不再格式化整个集合。摘要仍报告问题总数。
诊断文本不是稳定的序列化格式，也不是任意 key 或应用自定义消息的保密边界。
格式化预算不限制问题收集，结构化问题集合仍保持完整。


`MetadataError` 覆盖 metadata 读取和 schema 校验，校验结果可以暴露多个相互独立的问题。Filter
builder 报告畸形或不兼容表达式。Wire 错误区分领域限制、语法/envelope 失败和不支持版本。有界 metadata 与 schema 编码通过 `MetadataWireEncodeError::Domain` 保留 `MetadataError::WireLimitExceeded`；schema wire preflight 优先于 JSON 输出预算。通用 Serde 序列化返回 `S::Error`；有界 JSON 序列化失败使用 `Json`，V1 wire 限额失败使用 `Domain`。原先针对 schema wire 限额匹配 `Json` 的调用方应改为匹配 `Domain` 并读取 `kind`、`value` 和 `maximum`。诊断
保留有用的类型、数量和版本号，但不嵌入被拒绝的 metadata 值；这属于诊断脱敏，不承诺隐藏任意
用户 key 或错误文本。复合表达式、filter 和 schema 诊断共用一个累计资源预算；超出预算时使用
不完整 marker。

空输入归为 `MetadataWireDecodeError::Syntax`。`MetadataWireDecodeError::Decode` 保留共享
decoder 对非法 UTF-8、顶层类型不符和反序列化失败的分类，包括 `kind()` 与结构化
accessor。`Read`、`Budget`、`Quantity` 和
`Syntax` 继续使用原有的独立映射。标准 metadata 入口采用 `Redacted` 诊断；只有调用方在
转换前选择了 `Detailed`，才会保留详细来源。`InvalidJson` 变体仍可手工构造；标准 metadata
slice 解码入口也会在 wire 物化后的 payload 无法转换为 scalar metadata 值时返回该变体，例如
条目包含 collection payload。此转换发生在 wire 物化后，可能已不再保留原始源坐标。若调用方
原先将它视为 JSON 失败的完整集合，应增加 `Decode` 分支。展示文本和来源链深度不属于兼容性
契约。

`MetadataError::ValueAccess` 保存 boxed `ValueError`。缺失读取保留 `ValueMissing` 的原因、
源/目标类型、可选集合索引和原始转换错误，`Error::source` 保留这条来源链。
删除 `MetadataError::MissingValue`，schema 的 `TypeMismatch` 仍是独立领域错误。
可选/默认值读取使用对应的值缺失 predicate，不吞掉所有错误。

## Feature 与依赖架构

默认 feature 集仅包含核心能力。`filter` 提供 filter 所需依赖，`schema` 包含 `filter`，`json`
提供有界 JSON 支持及 JSON budget 集成；各类值类型独立由 feature 控制。应用应按边界只启用实际
需要的能力层。

## 兼容策略

兼容性分为三个维度：V1 wire 版本与规范对象输出、decoder 接受的输入表示范围，以及对调用方公开的错误/API 契约。wire 版本和规范输出稳定，不代表所有历史输入表示都会继续被接受。Rust API 兼容性是独立的维度。
