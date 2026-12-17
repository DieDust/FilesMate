# 独立搜索页：模块交付与宿主接线（2026-10-13）

主集成后续修复必须保留：`f51e157983520b264fc45af234da1b187d634dbc`（UI `a61e929ff1a39e51578445cc329b73747f8bc9f6ff38bb05c8f74b669f945040`）已将弹层入口改为 mouse-down 切换并消费后续 click，防止外部点击 defer 在 mouse-up 前撤销草稿。本分支已直接复用 `checkpoints/sol-search-popup-fixed-20261013/APPLY.patch`，仅作模块格式化；没有重新修同一 bug 或复试 GUI。集成必须取 `83278ab9e5457b2d1a6e1253ce10d258944b6f97` 的增量差异，保留已有共享 API/ChoiceGroup 和这项修复，不复制整个 mod.rs 覆盖主树。同步修复附加提交在已含 f51 修复的主集成中不重复应用。

增量分支 `parallel/20261013/search-page`，从搜索修整提交 `e90583a265916026a987e3fa9d160ad7077a43bc` 接续。仅修改 `search_ui/**`；总集成、宿主标签管理、后端和共享样式未改。

当前工作树和主集成源码均已核验：TabKind 只有 Directory/Settings，Browser 只有一份窗口级 SearchPanel/query_input。Tab 已独立持有 Session、ViewOptions、query_generation、ViewSummary、query_offset/offset、分页缓存、选择、预览和纵横滚动。索引搜索仍走 DirectoryClient.search_captured；结果 ticket 属于 Directory lane，另用 query_generation 拒收过期查询。无需新增索引或查询引擎。

主集成已修正 Quick accepted-query 捕获，但 quick_more 仍把查询提交到活动目录会话。这是本次真正独立搜索页的宿主阻塞项，不能用 advanced_search=true 冒充新页。本说明替代旧 HANDOFF 中“更多结果保持原主窗打开路径”的接线建议。

## 已实现的模块接口

- `SearchPage::new(session, SavedSearch, theme, cx)`：每个搜索标签创建独立的 Input 和 SearchPanel 实体，复用本轮筛选、排序、日期、键盘、主题和选择卡片，不共享目录编辑器。
- `SearchPageEvent { session, action }`：Search(Submit/Cancel/ClearHistory) 与 Page(source, offset) 均带固定页身份。页内分页按钮使用公共 PreviousPage/NextPage 命令；捕获 ticket/revision/query_generation。没有调用读取 Browser.query_input 的 search(offset)。
- `set_active`、`request_query_focus`、`panel`、`query`：切页仅暂停旧编辑器与关键词防抖；聚焦已有页不 restore、不重新提交、不改分页或目录选择。
- `accepted(ResultIdentity, SavedSearch, cx)`：宿主安装匹配 View 后确认查询；拒绝不同 session 的确认。`accepted_query` 返回此配对，不能把刚发出的请求当成 actor 接受结果。
- `candidate(PageStatus, cx)` / `plan_page_open`：首页/侧栏全局入口聚焦已有全局搜索页，保留其查询；不存在则创建空全局页，等待输入。Query/Results 请求仅在页结果当前可用且接受身份与实时投影匹配时复用完整查询、筛选、排序及已接受查询都相同的页，且不重新执行；不同或有未提交编辑时创建新页。候选只能由 SearchPage 生成，目录标签不会作为候选。
- `render_in_frame(page, frame, existing_results, PageStatus, window, cx)`：挂载页自己的编辑器、状态与分页，结果正文由宿主传入既有虚拟列表/详情表及预览组合。高亮、图标、列、文件路由和分页缓存保持唯一实现，不复制 Quick 的50行展示限制。
- `PageStatus { session, query_generation, ticket, state, view, offset }`：只读投影；view 必须同时匹配本页 session、当前 Directory ticket 和查询代次，才挂载结果、输出总数和窗口范围。offset 取已接受的 Tab.offset，不能取尚未返回的 options.query_offset。旧 ticket 的同代次索引刷新也不显示旧结果。

静态语义 ID：页 Group=55000，状态 Label=55001，上/下页=55002/55003。原 SearchPanel 541xx、结果行动态 ID、文件捕获及 host frame 继续复用。每个窗口只挂载活动搜索页。

## 宿主最小接线

`HOST-MINIMAL.patch` 是**结构和安全调用点片段**，基于读取时主集成文件生成，未应用。它增加 Search 标签的实体/订阅字段，防止 update_path 改写目录共享输入，改 Quick More 目标并为 Search 关闭 actor。它引用下面的 `open_search_page` 契约；**不能单独当作完整可编译宿主实现**。主集成需先实现下述按 session 执行路径及渲染接线，再整合片段。读取时原始文件 SHA 在 `HOST-PATCH-BASIS.json`，已有其他 WIP 时按具体函数合并，不覆盖整文件。

### 1. 创建或聚焦页

新增宿主函数 `open_search_page(request: search_ui::PageOpenRequest, cx: &mut Context<Browser>)`。首页和侧栏全局入口统一调用：

```rust
s.open_search_page(search_ui::PageOpenRequest::Global {
    directory: s.root.to_string_lossy().into_owned(),
}, cx);
```

Factory 顺序：从 Tab.search_page 收集 candidate（传入该 Tab 自己的 PageStatus）（活动页优先）→ plan_page_open → Focus 或 Create。Focus 查稳定 session 定位现有 Search 标签，激活后调用 request_query_focus；不得覆盖该页对象、SavedSearch、options、query_offset、offset、scroll、cache 或 selection。Create 分配新的 `Session::new(next(), context_path)` 与 Search Tab，不替换目录 Tab；context_path 为空时用现有注册根作宿主上下文，scope 仍 Global。遵守现有标签/队列上限，满额明确失败，不能退回覆盖目录。

每个 Tab 保存实体及宿主订阅：

```rust
let owner = tab.session.id;
let page = cx.new(|cx| search_ui::SearchPage::new(owner, seed, theme, cx));
if let Err(error) = page.update(cx, |p, cx| p.preferences(&prefs, Some(filter_commands), cx)) {
    self.operation_error(error, cx);
    return;
}
let subscription = cx.subscribe(&page, |host, _, event: &search_ui::SearchPageEvent, cx| {
    host.search_page_event(event.clone(), cx);
});
// Tab.search_page = Some(page); Tab.search_page_subscription = Some(subscription).
// Create.submit=true 时，注册订阅后只调用一次 page.submit(cx)。
```

SearchPanel/query_input 不再成为 Search Tab 的数据源。局部目录搜索沿用原本目录 Session；局部编辑器显式选全局并提交时可构造 Query(saved) 打开专页，但必须保留原目录 query/options/选择。Quick 入口和独立窗口继续存在，More 才携带已接受查询进入专页。

### 2. 按事件 session 执行，禁止临时切换 active

新增 `search_page_event(event, cx)`，首先 `tabs.iter().position` 查同时满足 kind=Search、Tab.session.id=event.session、SearchPage.session()=event.session 的页。找不到则丢弃。不能用当前 active，也不能临时替换 active/search_panel/query_input 调用旧 submit。

| action | 对目标页的最小动作 |
|---|---|
| Search(Submit(saved)) | 从 search_bridge 抽取现有 SavedSearch→SearchSnapshot 校验/转换为共用 helper；按找到的 index 安装该页 options、scope、query、search。新查询 query_offset=0，仅清该页缓存/选择/预览，begin Query 后 `reload(index)`；options.query/search 保持 Some，即使空关键词也不能变成目录模式。目录 Tab 不变。 |
| Search(Cancel) | 仅取消该 index 的 task 和 Lane::Query、设 Cancelled；不取消目录或文件事务。 |
| Search(ClearHistory) | 沿现有共享偏好清查询历史，通知各页 preferences；不 restore 各页草稿。 |
| Page { source, offset } | 核验 source.matches(live_view, tab.query_generation)、当前 ticket、Session.accepts，以及 offset 是 PageStatus.page_offsets 给出的上/下页。沿同一现有查询 DTO/actor 重新投影该页窗口，复用该页已接受 options，绝不读取共享输入或未应用筛选。 |

局部目录 submit_structured_search 与 Search 页使用同一校验/DTO helper，不创建另一条索引请求管线。页内范围/根变更仅更新该 Search Tab 的上下文与捕获根，不调用针对 Directory saved_tab 的导航恢复来改原目录。

### 3. View 安装与状态确认

在现有 DirectoryUpdate::View 接收、Session.accepts、query_generation 与 revision 校验后，用该 session 找 SearchPage；查询快照取与此 query_generation 配对的已提交 SavedSearch：

```rust
page.update(cx, |p, cx| {
    p.accepted(search_ui::ResultIdentity::from_view(&view), submitted_search, cx);
});
```

不要在发送请求时调用 accepted。查询历史/默认排序只在新查询首次接受时记录；选择或滚动刷新 revision 不重复写偏好。缓存、primary、top/top_row、fractional_offset、scroll、horizontal、preview 等继续留在同一 Tab。切回已有页不 reload，因此分页和选择按各自状态恢复。

### 4. 复用结果正文并挂页

主窗构建现有结果正文 `body`（详情表/其他视图、header、scrollbar 和预览）后，在 Search 分支包一层：

```rust
let tab = &self.tabs[self.active];
let page = tab.search_page.clone().expect("Search tab owns an editor");
let status = search_ui::PageStatus {
    session: tab.session.id,
    query_generation: tab.query_generation,
    ticket: tab.directory_ticket,
    state: &tab.session.state,
    view: tab.view.as_ref(),
    offset: tab.offset,
};
let body = search_ui::SearchPage::render_in_frame(
    &page, &frame, body.into_any_element(), empty_header, status, self.empty_filter_recovery(cx), w, cx,
);
```

Search 标签隐藏目录地址行和窗口级 Local 搜索编辑器。表头路由取这页的 panel，捕获页 session，调用 apply_header_sort；PageScope 和 Esc/dismiss_popup 同样取本页 panel。表格高亮继续取已提交 Tab.options.query，不取未提交输入。隐藏现有外层 previous/next 分页按钮，避免它们仍调用读取 Browser.query_input 的 search(offset)；只挂模块分页事件接口。Tab 标题使用 page.title(cx)，图标走共享 Search glyph。

### 5. 标签生命周期与全局入口

所有激活路径（鼠标、UIA、设置返回、标签关闭等）先对原 SearchPage set_active(false)，新页 set_active(true)；原目录草稿按现有 persisted_draft 存档。不要反复 restore SearchPage，其实体即每页的编辑状态。关闭 Search 页发送 DirectoryCommand::Close(该 session)，释放该页 actor、task、preview 与订阅；保留“至少一个目录标签”的目录计数规则。

主页/侧栏全局入口只走 Global request，不通过 submit_structured_search 修改活动目录。设置返回需记真实原标签 session，可回 Search；与目录互不覆盖。现有 schema 的 saved_tab/workspace_snapshot、休眠、跨窗口移交只识别 Directory；主集成若要持久化或移交 Search 页，需沿现有 session 仓库增加明确 Search 类型，不能伪装成目录 SavedTab。本模块实现的是驻留实体切页保留；没有新增磁盘 schema 或承诺重启/关闭后恢复。

## 本轮检查与待实测

本模块离线 cargo check 通过，36 个警告、0 错误，其中新增警告来自尚未接入的 Page 接口；不会用 allow 掩盖。21 项小型 rustc 纯逻辑测试通过（原13项＋新8项）：全局入口不覆盖页、不同/未提交查询新建页、完全相同查询聚焦且不重查、空全局页不自动扫、过期 session/ticket/revision/query_generation 拒收、全量分页范围与 offset 事件、UIA ID 隔离。日志在 E 工作树 `cache/search-page-checks/cargo-check.log` 和 `cache/search-pixel-checks/page-tests.log`；无大型桌面 test binary或重型基准。

主线程需整合后串行实测：A/B 两目录已有选中与滚动；全局入口新页 C 不改变 A/B；C/D 各自关键词、筛选、排序和第2页切换恢复；相同 More 聚焦且不重查，不同 More 新建；Search→Settings→Directory→Search 不串输入；失活时旧防抖不提交到新活动目录；延迟 Submit/Cancel/Next 按 session 路由；错误与空结果保留页；关闭 C 不关闭 D 或目录 actor；文件打开/定位/复制/预览仍捕获本页身份。三主题、最大字号、窄窗、共享动画、高亮、跨窗口与磁盘恢复均没有本轮新 GUI 验收。
