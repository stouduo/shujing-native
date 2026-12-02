# 数镜驱动插件契约(v2)

数镜不再为"无 Rust 客户端"的数据库内置驱动;使用者可以**自己实现或安装驱动插件**
接入任意数据库(Oracle / 达梦 / RocketMQ 控制台 / 任何 agent 能解释的东西)。

## 安装(使用者)

把插件目录放进 `~/.shujing-native/plugins/`:

```
~/.shujing-native/plugins/
└── oracle-driver/
    ├── plugin.toml      # 清单
    └── agent            # 可执行文件(任何语言:Rust/Go/Python/脚本…自带运行时)
```

在数镜里新建连接:类型选 **Plugin**,「驱动插件」填清单里的 `name`,按插件的
说明填 host/port/user/password/database。

## 清单 plugin.toml

```toml
name = "oracle-driver"        # 插件名(连接里引用它)
kind = "driver"               # 驱动型插件
version = "0.1.0"
description = "Oracle 连接(oracle 实例)"
db_types = ["oracle"]         # 本插件提供的自定义类型名(可多个)
exec = "./agent"              # 可执行文件,相对插件目录
```

## 运行时契约

宿主 spawn `exec`(工作目录=插件目录),**stdin/stdout 上每行一个 JSON-RPC 2.0**
(与数镜 MCP Server 同构)。方法集:

| 方法 | 参数 | 返回 result |
|---|---|---|
| ping | `{}` | `{ok:true}` |
| connect | `{host,port,user,password,database,file_path}` | `{version:"..."}` |
| databases | `{}` | `{databases:["db1",...]}` |
| tables | `{database}` | `{tables:[{name,kind:"table"\|"view",comment}]}` |
| structure | `{database,table}` | `{columns:[{name,type,nullable,default,comment,pk}],pk:["col"]}` |
| query | `{database,sql,max}` | `{columns:[..],rows:[[字符串..]..],affected,truncated}` |
| count | `{database,table}` | `{count:n}` |
| execute_batch | `{database,sqls:[".."]}` | `{affected:n}`(表格回写;语句为 ANSI 双引号样式,**agent 应在内部事务中执行**) |

- 值一律字符串化(与数镜网格 text 协议对齐);NULL = JSON null
- 错误:`{"error":{"message":"..."}}`;数镜把 message 展示给用户
- 连接参数语义由 **agent 自己解释**(Oracle agent 拼 thin URL、RocketMQ agent 用
  addr……),数镜零方言知识;`file_path` 供文件库类驱动使用(DuckDB 官方插件
  按它打开库文件;网络类驱动忽略)
- 官方插件 **DuckDB 驱动**(`db_types = ["duckdb"]`):引擎已从主程序分离
  (批次126),连接类型仍选 DuckDB,数镜自动按 db_types 找到插件拉起 sidecar
- 官方插件安装(批次127):插件管理弹窗「官方插件」一键下载安装;资产挂在本
  仓库 Release(`shujing-duckdb-driver-<os>-<arch>.gz`,gzip 分发,安装器按
  魔数自动解压;下载走 api.github.com 资产端点),清单 sha256 由安装器本地计算
- 生命周期:每个数镜连接 = 一个 agent 进程;数镜断开即 kill

## 最小示例

参考 `crates/core/tests/plugins-sample-driver/`(python,内存假数据)——
`cargo run -p shujing-core --example e2e_plugin` 验证全链路(握手/库/表/结构/
查询/计数/重启恢复)。

## 安全与边界

- agent 以数镜同用户权限运行;它能访问什么由它自己的实现决定——**只安装可信插件**
- v1 契约不含数据传输/备份;表格回写走 execute_batch(语句 ANSI 双引号样式,原子性由 agent 内部事务保证)
- v1 无签名/商店;第三方分发渠道请自行校验哈希
