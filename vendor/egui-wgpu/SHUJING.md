# 数镜使用的 egui-wgpu 0.31.1

源码来自 Cargo 锁定的 [egui-wgpu 0.31.1](https://github.com/emilk/egui/tree/1669e52a7ccfc3489c1b0999b9ed48894a0b3887/crates/egui-wgpu)。原始 crate 的 SHA-256 为 `d319dfef570f699b6e9114e235e862a2ddcf75f0d1a061de9e1328d92146d820`，沿用上游 [MIT](LICENSE-MIT) 或 [Apache 2.0](LICENSE-APACHE) 许可。

数镜通过工作区的 `[patch.crates-io]` 固定这个版本。渲染器的顶点、索引缓冲区是私有字段，应用层没有更改上传方式的接口。源码改动集中在 [renderer.rs](src/renderer.rs) 的 `SlicedBuffer::upload` 和两个调用点。

- Apple Silicon 的 Metal 集成显卡支持直接映射时，由应用请求 `MAPPABLE_PRIMARY_BUFFERS`。每次更新分配精确大小的映射缓冲区，填好数据后解除映射，再交给 wgpu 绘制。旧帧的资源交由 wgpu 维护，避免等待 GPU。
- 保留原来的队列上传路径。启动时设置 `SHUJING_WGPU_UPLOAD=staging` 可在同一构建上切回该路径。纹理、统一缓冲区、截图、着色器和交换链保持上游实现。
- 升级 egui 时先检查上游是否已经支持直接上传。对照上游变更并重跑界面截图及 `experiments/ui-lab/performance.py --mode compare --compare-uploads`。
