# ICE Code 的 iced_graphics 补丁

来源为 [iced_graphics 0.14.0](https://github.com/iced-rs/iced/tree/3997291f318a8bc06fa522f5579836fb3feb94df/graphics)，沿用上游 MIT 许可。Cargo 清单、字体和源码取自对应的 crates.io 发布包。

唯一的源码差异在 [text/editor.rs](src/text/editor.rs)。`Content::with_text` 仅向渲染器传入正文，因此 `with_viewport` 在当前线程的构造作用域内向下一个编辑器传入初始尺寸和布局回调。作用域退出时恢复此前的状态。未使用该入口的编辑器保持默认行为。

视窗预算、滚动锚点和离屏回收放在 [iced-code-editor](../../crates/iced-code-editor/src/viewport.rs)。升级 iced 时核对上游是否已有等价的构造参数和缓存释放接口，并复测行号、选区、首屏与跳转。
