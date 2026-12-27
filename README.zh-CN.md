<p align="center">
  <img src="app/src-tauri/icons/128x128@2x.png" width="96" height="96" alt="Agendar 图标">
</p>

<h1 align="center">Agendar</h1>

<p align="center">
  <b>像 product manager 一样管理你的 agent 团队。</b><br>
  编程 agent 的工作议程：计划、问题和交付都在一处，你只看待你处理的事。
</p>

<p align="center">
  支持 Claude Code、Codex、Cursor、Antigravity、opencode、pi，以及任何能跑 shell 的 agent。
</p>

<p align="center">
  <a href="https://github.com/Maolon/agendar/actions/workflows/check.yml"><img src="https://github.com/Maolon/agendar/actions/workflows/check.yml/badge.svg" alt="check"></a>
  <a href="https://github.com/Maolon/agendar/releases/latest"><img src="https://img.shields.io/github/v/release/Maolon/agendar?sort=semver" alt="最新版本"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT 许可证"></a>
  <img src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-lightgrey" alt="macOS、Windows、Linux">
</p>

<p align="center">
  <a href="README.md">English</a> | 简体中文
</p>

## 为什么做这个

Product manager 不会盯着团队敲键盘。他们对好计划，拍板只有自己能定的问题，再看 demo。

带一群编程 agent 时，干的是同一份活，面对的却是满屏终端。一个 agent 停在你没切过去的标签页里等回答，另一个说“做完了”，没人核验。Agendar 就是这张办公桌。agent 照旧在原来的地方跑，你只用看一张「待你处理」清单。

## 桌前的一天

Lantern 是一个虚构的阅读应用，几个 agent 正在开发它。

<table>
  <tr>
    <td width="34%" valign="top">
      <sub>9:00</sub>
      <h3>看计划</h3>
      <p>agent 自己列出步骤和依赖。谁在做哪一步、预计几点做完，一眼就能看清。完成时间会按以往步骤的实际耗时调整。</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/plan-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/plan-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/plan-dark.webp">
        <img src="docs/images/plan-light.webp" alt="Lantern 项目：正在工作的 agent 和预计完成时间，以及步骤依赖图">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>9:20</sub>
      <h3>拍个板</h3>
      <p>问题以卡片形式出现：两到四个选项、各自代价、推荐项，以及回答后能解开哪些步骤。答案发回提问的会话，它接着做。</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/decide-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/decide-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/decide-dark.webp">
        <img src="docs/images/decide-light.webp" alt="回答一个问题：三个选项和各自的后果，选中推荐项，得到回执">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>9:40</sub>
      <h3>审阅交付</h3>
      <p>“做完了”只是一种说法。交付里附有 demo、关键 diff，也标出哪些还没证实。接受，或写上意见退回。</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/review-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/review-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/review-dark.webp">
        <img src="docs/images/review-light.webp" alt="审阅一次交付：diff、测试记录、已证实和未证实的部分，然后接受">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>10:30</sub>
      <h3>聊清楚</h3>
      <p>还没到拍板的事放在讨论里：计划草稿、顺带的发现、能逐行批注的报告。讨论从不卡住步骤。</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/threads-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/threads-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/threads-dark.webp">
        <img src="docs/images/threads-light.webp" alt="和 agent 的一条讨论：一份报告、两条批注和对应的答复">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>14:00</sub>
      <h3>看谁做了什么</h3>
      <p>哪个 agent 替谁干活，每个步骤实际花了多久、原估多久，以及用掉的 token 按 API 价格折算多少钱。</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/agents-still-dark.webp">
        <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/agents-still-light.webp">
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/agents-dark.webp">
        <img src="docs/images/agents-light.webp" alt="Agents 标签页：会话、完成的步骤，以及按 API 价格折算的 token 用量">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>16:00</sub>
      <h3>分好额度</h3>
      <p>几个项目常共用一份订阅。登记成资源，给各项目定计划和上限。用量由 agent 上报，不轮询服务商。<a href="docs/resources.md">协议</a>公开。</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/resources-dark.webp">
        <img src="docs/images/resources-light.webp" alt="资源：团队订阅本周还剩 61%，3 天后重置；图像 API 还剩 32.6 美元">
      </picture>
    </td>
  </tr>
  <tr>
    <td width="34%" valign="top">
      <sub>18:00</sub>
      <h3>离开一会儿</h3>
      <p>最要紧的问题挂在菜单栏里，点开或从通知里就能批准推荐项。难以撤销的选择，仍留到主窗口确认。</p>
    </td>
    <td width="66%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/tray-dark.webp">
        <img src="docs/images/tray-light.webp" alt="菜单栏面板：最要紧的问题和“批准推荐项”按钮" width="260">
      </picture>
    </td>
  </tr>
</table>

**桌上还有这些**

- **决策点。** agent 会列出它打算自己拍板的选择。趁后续工作还没压上去，你可以先暂缓、叫停或撤回。
- **状态自动修正。** 会话一断，它占着的步骤立刻释放。久无动静的会话有 30 分钟到 6 小时宽限，按步骤节奏定。等你回答的步骤不会被释放。
- **常驻值守。** 盯订阅源、等故障这类没有终点的步骤单独放，不算逾期。
- **预算和策略。** 开工满四小时还没有 demo，会标成“未验证”。策略（严格、均衡、自动驾驶）决定哪些问题必须问你，哪些允许 agent 先按假设推进。
- **报告。** Markdown、Mermaid 图、GIF 和 MP4，直接在应用里看。
- **搜索。** 跨项目、步骤、决策、报告和交付搜索。
- **界面语言。** English、简体中文、繁體中文，支持浅色和深色模式。

Agendar 不派活。除非你开启[唤起](#可选唤起wake)，它也不会启动任何会话。

## 工作方式

0. **agent 登记自己的会话。** Claude Code 和 Codex 由 hooks 自动完成。其他 agent 先运行一次 `init`；不带参数的 `agendar init` 会登记一个通用的 shell 会话。

   ```sh
   agendar init --harness claude_code --repo "$PWD" --project <project-slug>
   ```

   它会输出 `data.context_prefix`：已经填好 `--vault`、`--project` 和 `--session` 的 `agendar` 命令。下面的每条命令，agent 都带着这个前缀运行。

1. **agent 查看看板并汇报进度。** 认领一个步骤，报上预计完成时间。

   ```sh
   agendar board
   agendar progress started --node core/wake --eta 30m..1h30m
   ```

2. **agent 提问。** `ask` 立即返回，并告诉 agent 要不要等。agent 先把不依赖这个答案的步骤做完，再等你的回答。

   ```sh
   agendar ask --question "Delete the build cache?" \
     --option "Delete: frees 49 GB" --option "Keep: next build is fast" --recommend 1
   agendar wait <ask-id>
   ```

3. **你回答。** 卡片出现在“待你处理”下面。选一个选项，或者自己写答案。agent 那边的 `wait` 收到回执后照着执行，再运行 `agendar ack <answer-id>` 确认。

4. **agent 交付，你验收。** 点“接受”，步骤关闭。点“退回”，步骤重新打开，你的批注会直接发回给同一个会话。

   ```sh
   agendar deliver --node core/wake --attempt <attempt-id> --json delivery.json
   agendar wait --delivery <delivery-id>
   agendar settle
   ```

这些命令由 agent 从 [Agent Skill](skills/agendar/SKILL.md) 里学会，不需要你手敲。

## 讨论还是卡片

和 agent 沟通有两种方式，用一条规则区分：

- **卡片（`agendar ask`）会阻塞。** 用于只有你能做的决定：两到四个选项、做不做、批准、同意。它出现在“待你处理”里，依赖它的步骤会等它；agent 照你的回答执行后再确认（`agendar ack`）。
- **讨论（`agendar mail`）不阻塞。** 用于开放式的交流：计划或 RFC 草稿、调研简报、顺带发现的问题、里程碑的讲解。你可以在应用里为项目的 agent 发起讨论。agent 用 `agendar mail open` 发起，用 `agendar mail reply` 回复。讨论以未读状态留在“讨论”里，从不进入“待你处理”，也不卡住任何步骤。
- **附件。** 任何不超过 50 MiB 的文件都能放进讨论，在应用里添加或用 `--file PATH`。文档、图片和视频可以直接预览。从讨论里打开的文件是临时副本，改动请另存到别处。
- **报告批注。** 在报告上逐行批注，并在它所在的讨论里发出。agent 在一次 `mail reply` 里逐条答复（已处理、不采纳，或反问）。

讨论里一旦出现需要你选择的事，agent 会把它做成卡片（`agendar ask`），再在讨论里附上链接（`mail reply --ask <ask-id>`）。在讨论里用纯文本列选项会被拒绝。日常进度走 `agendar pulse`，不发到讨论里。

## 可选功能

以下功能都要你主动开启。

### 可选：唤起（Wake）

默认情况下，你的回答只会送到仍在运行的会话（见常见问题“我的回答怎么送到 agent 手里？”）。唤起让这台电脑也能触达当前没有 agent 在跑的项目。你需要在本机的 `wake.json` 里开启（`agendar wake init-sample` 会打印一份默认关闭的示例），再在**设置**里按项目开启。每个项目选一种模式：

- **热唤起（Warm）。** 向项目里已经在终端中运行的 agent 发信号。目前只支持运行在 Herdr 终端里的 agent。
- **冷唤起（Cold）。** 有讨论在等、又没有 agent 在线时，为项目启动一个 agent。启动提示是固定的，只包含项目名和讨论 id，不含你写的任何文字。冷却时间、同时运行的 agent 数上限和每小时熔断器会限制它。
- **冷+热。** 先尝试已经在跑的 agent，没有再启动新的。
- **手动。** 不会自行唤起。点**唤起 Agent**时才启动一个。

`agendar wake status` 显示这台电脑会怎么做，`agendar wake inspect` 显示有什么在等、每次唤起为什么执行或被拦下。

### 可选：Peer 快速同步

共用同一个同步 Vault 的机器，要等同步服务把文件送到，才能看到彼此的改动。Peer 快速同步在你自己的设备之间加一条直连通道，走局域网或 Tailscale，只在已配对的设备之间使用双向 TLS（TLS 1.3）。它默认关闭；关闭时不监听任何端口，也不做任何广播。

```sh
agendar peer enable                  # 在这台电脑上开启
agendar peer invite                  # 一次性配对链接，60 秒内有效
agendar peer join <agendar-pair-uri> # 在另一台设备上加入
agendar peer status
agendar peer disable                 # 不监听端口，不做 mDNS
```

开启并配对后，桌面应用会运行 peer 守护进程：它在你的网络上监听，只接受已配对的设备，并用 mDNS 广播自己。只用静态地址或 Tailscale 时，可以运行 `agendar peer serve --no-mdns`。对端发来的内容落在 Vault 旁边的本地缓存里，从不写进 Vault 本身。同步文件夹始终是持久保存的那一份。

### iPhone 和 Apple Watch

iPhone 和 Apple Watch 配套应用正在开发中，尚未发布。iPhone 应用打开的是同一个 Vault，所以 Vault 必须放在 **iCloud Drive** 里。它显示“待你处理”、讨论、项目和验收，可以直接在手机上作答；还可以通过 Peer 快速同步和 Mac 配对，在 iCloud 送达之前看到改动。Apple Watch 显示有什么在等你，只能批准低风险的推荐决策，其余的会转到 iPhone 上处理。

## 支持的 agent

| Agent | 接入方式 |
|---|---|
| Claude Code | Hooks。后台 hook 会用你的回答或验收结果唤醒空闲会话 |
| Codex | Hooks。线程在下一轮拿到你的回答 |
| Antigravity | MCP 服务器和 hooks |
| Cursor、opencode、pi | MCP 服务器（`agendar mcp`），提供 `ask` 和 `wait` 等工具 |
| 任何能跑 shell 的 agent | `agendar` 命令行和 Agent Skill |

Paseo、Conductor 这类 agent 环境，以及 Claude 和 Codex 桌面应用，是运行 agent 的车间。Agendar 放在它们旁边配合使用，哪一个都能搭。

## 安装

**1. 下载应用。** 到[最新版本](https://github.com/Maolon/agendar/releases/latest)页面下载。命令行工具已经内置在应用里，不用另外安装。

| 平台 | 文件 |
|---|---|
| macOS，Apple 芯片 | `Agendar_<version>_aarch64.dmg` |
| macOS，Intel | `Agendar_<version>_x64.dmg` |
| Windows | `Agendar_<version>_x64-setup.exe` |
| Linux | `.deb` 或 `.AppImage` |

首次启动时，设置向导会让你选择存放议程的文件夹，并询问是否把 `agendar` 链接到 PATH。在你点击按钮前，它不会安装任何东西。

> **macOS：** 应用尚未公证。首次打开后，请到**系统设置 > 隐私与安全性**里点击**仍要打开**。或者在终端运行一次
> `xattr -dr com.apple.quarantine /Applications/Agendar.app`。
> 当前构建使用 ad-hoc 签名，而不是 Developer ID 签名。macOS 会把每个新版本当作一个新应用，所以更新后它可能再次询问通知或文件夹权限，也可能悄悄关闭通知。更新后请到**系统设置 > 通知**里检查一下。
> **Windows：** SmartScreen 可能提示发布者未知，选择**更多信息 > 仍要运行**。

**2. 接入你的 agent。** 在 **设置 > Agent** 里操作，或者在 agent 所在的终端里运行：

```sh
agendar bind              # 自动识别 harness，先显示计划
agendar bind --yes        # 写入：添加 hooks 或 MCP 服务器
agendar bind --all --yes  # 这台机器上的所有 harness
agendar bindings          # 查看这台机器上每个 harness 的接入情况
```

**3. 让 agent 掌握这套流程。** 在 **设置 > Agent** 里安装 Agent Skill，或者运行：

```sh
agendar skill install --yes   # 把 CLI 自带的 skill 链接到每个 agent
agendar skill status          # CLI 升级后显示 stale，再装一次即可
```

也可以用 `npx skills add Maolon/agendar -g`；对这种安装，`skill install` 不会动它，除非加上 `--replace`。

每个版本还单独提供独立的 `agendar` 命令行包（`agendar-cli-*`），方便装在只跑 agent 的机器上。每个文件都附有 `.sha256` 校验和。

**比上一个版本新的功能。** 本页介绍的是 `main` 分支。讨论、决策点、资源、Agents 标签页、常驻值守、唤起、Peer 快速同步、`bind --all` 和 `skill install` 都在 0.2.0 之后加入，现在想用需要[从源码构建](#从源码构建)。

## 原则

- **本地。** 记录是保存在同一个文件夹（Vault）里的 JSON Lines 纯文本文件。你可以把它放进 iCloud Drive、OneDrive、Dropbox、Syncthing 同步，也可以只留在本地磁盘。
- **没有服务器，没有账号。** 每台机器只往自己的文件里追加记录。共用同一个文件夹的多台机器靠重放事件达成一致。
- **没有遥测。** 更新检查默认开启，会访问 GitHub releases API。它不会安装任何东西，也随时可以关掉。如果你开启 Peer 快速同步，应用会在局域网或 Tailscale 上监听已配对的设备，走双向 TLS。
- **默认关闭。** 唤起和 Peer 快速同步在你开启之前什么都不做。
- **先征得同意。** 设置向导在你点按钮之前什么都不装。`agendar install-hooks`、`agendar install-mcp` 和 `agendar skill install` 默认只打印计划，加 `--yes` 才会写入。
- **状态如实。** agent 自称的“完成”显示为“Agent 称”。只有应用实际观察到的结果才显示为“已查看”。
- **开源。** MIT 许可证。

## 常见问题

**它和 Paseo、Conductor，或者 Claude、Codex 桌面应用这类 agent 环境有什么不同？**
那些工具负责运行 agent：给每个 agent 分配 worktree、终端和对话窗口。它们是车间。Agendar 不运行 agent。它是摆在任意环境旁边的看板和决策回路，能同时覆盖你正在用的所有环境。如果你只用一个环境、一次只跑一个 agent，它自带的对话窗口可能就够用了。

**Agendar 会启动 agent 或者派活吗？**
从不派活。计划由 agent 自己声明，步骤由 agent 自己认领。你负责回答问题、审阅交付、修改项目目标，或者暂停、砍掉步骤。Agendar 记录这些决定。启动会话的功能默认关闭：除非你明确开启并为项目配置[唤起（Wake）](#可选唤起wake)，Agendar 不会启动任何会话，也从不停止会话。

**我的回答怎么送到 agent 手里？**
在 Claude Code 里，后台 hook 会等待你的回答，拿到后直接唤醒空闲会话。Codex 通过 hooks 在线程的下一轮拿到回答。走 MCP 的 agent 调用 `wait` 工具。其他 agent 运行 `agendar wait <ask-id>` 或读取 `agendar inbox`。开启[唤起](#可选唤起wake)后，等待中的讨论或回答还能触达当前没有 agent 在跑的项目。

**我一直不回答会怎样？**
卡片可以带默认项。倒计时结束后，agent 会先按推荐项继续推进，这个回答则会作为一条待确认的假设显示给你。如果没有默认项，当前步骤会暂停等待，其他步骤照常进行。

**我的数据在哪里？**
全在你设置时选定的文件夹里，保存为普通文件，另外在应用的本地数据目录里有一份索引。没有遥测。更新检查默认开启（可以关掉），会访问 GitHub。如果你开启 Peer 快速同步，应用会在局域网或 Tailscale 上监听，并通过双向 TLS 与已配对的设备交换 Vault 记录。应用会读取本机 Claude Code 和 Codex 日志里的 token 计数来显示用量，不保留消息内容。

**几台机器可以共用一份议程吗？**
可以，把它们指向同一个同步文件夹就行。Peer 快速同步还可以在它们之间加一条直连通道。这套机制已经用模拟主机测试过，不过真实的多机使用目前还不多。

**支持哪些平台？**
macOS（Apple 芯片和 Intel）、Windows 和 Linux。日常测试都在 macOS 上进行。Windows 和 Linux 能正常构建并通过 CI 测试，但实际使用还很少。

**要钱吗？**
不要。Agendar 免费且开源。

## 从源码构建

需要 Rust 1.94.1（在 `rust-toolchain.toml` 里固定）、Node 26 和 `pnpm@10.33.2`。

```sh
pnpm -C app install --frozen-lockfile
cargo test --workspace
pnpm -C app test

# 用示例数据运行应用，不需要设置
cd app && VITE_AGENDAR_FIXTURES=1 pnpm dev

# 构建可安装的应用（命令行工具打包在里面）
cd app && node scripts/bundle-cli.mjs && pnpm exec tauri build --bundles app
```

目录结构：

- `crates/agendar-core`：事件模型、只追加的存储、SQLite 索引，以及把事件收敛为计划、进度、决策和预测的 reducer。
- `crates/agendar-cli`：agent 运行的 `agendar` 命令，包括 MCP 服务器和各 harness 的 hooks。
- `crates/agendar-peer`：可选的 Peer 快速同步，基于局域网或 Tailscale 的 mTLS 传输，只写入 Vault 旁边的本地缓存。
- `crates/agendar-icloud`：macOS iCloud Drive 中 Vault 的同步健康检查，读取时不会下载已被移出本机的文件。
- `crates/agendar-notify`、`crates/agendar-chrome`、`crates/agendar-materialize`、`crates/agendar-ffi`：桌面原生通知、macOS 窗口外观、读取时下载被 iCloud 移出本机的 Vault 文件，以及面向移动端、封装 core 的 UniFFI 接口层。
- `app/`：桌面应用（Tauri 2、React 和 TypeScript）。
- `skills/agendar/`：Agent Skill。

改动和发版流程见 [`CONTRIBUTING.md`](CONTRIBUTING.md)，修改代码的规则（对人和对编程 agent 均适用）见 [`AGENTS.md`](AGENTS.md)。

## 许可证

[MIT](LICENSE)。内置的模型价格表来自 [LiteLLM](crates/agendar-core/src/pricing/LICENSE-litellm)，同为 MIT 许可。
