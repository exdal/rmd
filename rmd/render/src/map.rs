use crate::{Frame, renderer::BLACK};

// one image per drawn map view, in the order the interface numbers them
pub(crate) fn record(module: &mut gir::Module<'_>, frame: &Frame<'_>) -> Vec<gir::ValueId> {
    frame
        .map_views
        .iter()
        .filter(|view| !view.rect.is_empty())
        .enumerate()
        .map(|(index, view)| {
            let scene = module.transient_image(&gir::ImageInfo {
                extent: gir::Extent3D::new(view.rect.width, view.rect.height, 1),
                format: gir::Format::RGBA8_SRGB,
                usage: gir::ImageUsage::COLOR_ATTACHMENT | gir::ImageUsage::SAMPLED,
                name: Some(&format!("map view {index} scene")),
                ..Default::default()
            });
            module.clear(scene, &BLACK);

            scene
        })
        .collect()
}
