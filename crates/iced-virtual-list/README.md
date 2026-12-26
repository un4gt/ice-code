# iced-virtual-list

可变行高的虚拟列表，搭配 iced 0.14 的 `scrollable` 使用。只依赖 iced，行里放什么、如何读取数据以及滚到哪一行由调用方决定。

每个列表在应用状态中保存一个 `Window`。首帧用估算行高和指定范围构建，重绘后将列表报告的 `Window` 写回状态。后续按实测行高、视口和上下各一屏的缓冲范围构建控件。

```rust
use iced::{Element, widget::{scrollable, text}};
use iced_virtual_list::{Row, Window};
use std::sync::Arc;

#[derive(Clone, Debug)]
enum Message {
    Measured(Window),
}

struct Results {
    labels: Vec<String>,
    rows: Arc<[Row]>,
    window: Window,
}

impl Results {
    fn update(&mut self, message: Message) {
        let Message::Measured(window) = message;
        self.window = window;
    }

    fn view(&self, revision: u64) -> Element<'_, Message> {
        let plan = self.window.plan(self.rows.clone(), 4.0, revision, 0..24);
        let children = plan.indices()
            .map(|i| text(self.labels[i].as_str()).into())
            .collect();
        scrollable(plan.finish(children, Message::Measured)).into()
    }
}
```

- 每行提供唯一稳定的 `Row { key, estimate }`，其中高度以逻辑像素计，不含行间距。排序或过滤时同时更新元数据和内容顺序，行键保持不变。列表内容不变时复用同一个 `Arc<[Row]>`。
- 宽度、字体或其他排版条件变化时更新 `revision`，使旧行高失效。列表整体换成另一份数据时可以重置 `Window`。
- 在遍历 `plan.indices()` 前调用 `plan.pin(index)`，可以额外挂载正在编辑、打开菜单或等待定位的行。定位完成后取消固定。跳转、滚动锚点和跟随末尾由外层滚动容器处理。
- 每个索引按原顺序提供一个控件。先构建所有行再过滤会抵消虚拟列表的收益。列表保留每行的元数据和累计高度，离屏行的控件状态会被释放，需跨滚动保留的状态由调用方按行键保存。

接入示例可见 [会话侧栏](../desktop-panels/src/sidebar/list.rs) 和 [聊天记录](../desktop-transcript/src/transcript/windowing.rs)。
