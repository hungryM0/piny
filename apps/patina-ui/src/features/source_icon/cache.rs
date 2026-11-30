use gpui_kit::{BackgroundExecutor, Image, ImageFormat, RenderImage, SvgRenderer};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone)]
pub(crate) struct SourceIcon {
    pub(crate) image: Arc<Image>,
    raster: Arc<std::sync::OnceLock<Option<IconRaster>>>,
    renderer: SvgRenderer,
}

pub(crate) struct IconRaster {
    pub(crate) pixels: Arc<RenderImage>,
    pub(crate) color: Option<u32>,
}

pub(crate) struct RetainedIcons {
    remaining: usize,
    bytes: usize,
}

impl Default for RetainedIcons {
    fn default() -> Self {
        Self {
            remaining: 256,
            bytes: 8 * 1024 * 1024,
        }
    }
}

impl RetainedIcons {
    pub(crate) fn admit(&mut self, key: &str, icon: Option<&SourceIcon>) -> bool {
        let bytes = key.len()
            + icon.map_or(0, |i| {
                i.image.bytes.len()
                    + i.prepared()
                        .and_then(|r| r.pixels.as_bytes(0))
                        .map_or(0, |b| b.len())
            });
        if self.remaining == 0 || bytes > self.bytes {
            return false;
        }
        self.bytes -= bytes;
        self.remaining -= 1;
        true
    }
}

impl SourceIcon {
    #[cfg(test)]
    fn from_png(bytes: Vec<u8>, renderer: SvgRenderer) -> Option<Self> {
        let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
        let icon = Self::encoded(image, renderer);
        icon.raster()?;
        Some(icon)
    }

    fn encoded(image: Arc<Image>, renderer: SvgRenderer) -> Self {
        Self {
            image,
            renderer,
            raster: Default::default(),
        }
    }

    pub(crate) fn prepared(&self) -> Option<&IconRaster> {
        self.raster.get()?.as_ref()
    }

    pub(crate) fn raster(&self) -> Option<&IconRaster> {
        self.raster.get_or_init(|| self.decode()).as_ref()
    }

    fn decode(&self) -> Option<IconRaster> {
        let image = &self.image;
        let pixels = image.to_image_data(self.renderer.clone()).ok()?;
        let size = pixels.size(0);
        let color = if image.bytes.get(24) == Some(&16) {
            patina_activity_model::icon_color(&image.bytes)
        } else {
            patina_activity_model::icon_color_from_bgra(
                pixels.as_bytes(0)?,
                size.width.0 as u32,
                size.height.0 as u32,
            )
        };
        Some(IconRaster { pixels, color })
    }
}

pub(crate) async fn read_apps(
    client: std::rc::Rc<crate::client::Client>,
    keys: Vec<String>,
    first_screen: std::collections::HashSet<String>,
    known: Vec<SourceIcon>,
    executor: BackgroundExecutor,
    renderer: SvgRenderer,
) -> Result<Vec<(String, Option<SourceIcon>)>, patina_desktop_protocol::RequestError> {
    let images = client.icons(keys.clone()).await?;
    Ok(executor
        .spawn(async move {
            let mut by_content = HashMap::<u64, Vec<SourceIcon>>::new();
            for icon in known {
                let bucket = by_content.entry(icon.image.id()).or_default();
                if !bucket
                    .iter()
                    .any(|other| Arc::ptr_eq(&other.image, &icon.image))
                {
                    bucket.push(icon);
                }
            }
            let prepared: HashMap<_, _> = images
                .into_iter()
                .filter_map(|(name, bytes)| {
                    let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
                    let bucket = by_content.entry(image.id()).or_default();
                    let icon = match bucket.iter().find(|i| i.image.bytes == image.bytes) {
                        Some(icon) => icon.clone(),
                        None => {
                            let icon = SourceIcon::encoded(image, renderer.clone());
                            bucket.push(icon.clone());
                            icon
                        }
                    };
                    let name = name.to_lowercase();
                    if first_screen.contains(&name) {
                        icon.raster()?;
                    }
                    Some((name, icon))
                })
                .collect();
            keys.into_iter()
                .map(|key| {
                    let icon = prepared.get(&key.to_lowercase()).cloned();
                    (key, icon)
                })
                .collect()
        })
        .await)
}

#[cfg(test)]
mod measurements {
    use super::*;
    use std::time::Instant;
    #[test]
    #[ignore = "paired CPU timings of distinct display icons"]
    fn png_decode_and_color() {
        let renderer = SvgRenderer::new(Arc::new(()));
        let fixtures: Vec<_> = (0_u8..48)
            .map(|id| {
                let bgra: Vec<_> = (0_u8..64)
                    .flat_map(|y| {
                        (0_u8..64).flat_map(move |x| {
                            [
                                x.wrapping_mul(5),
                                y.wrapping_mul(7),
                                id.wrapping_mul(11),
                                [0, 64, 128, 255][usize::from((x ^ y) % 4)],
                            ]
                        })
                    })
                    .collect();
                patina_activity_model::icon_png_from_bgra(&bgra, 64, 64).unwrap()
            })
            .collect();
        for variant in ["baseline", "shared", "shared", "baseline"] {
            let start = Instant::now();
            let mut colors = Vec::new();
            for bytes in &fixtures {
                let color = if variant == "shared" {
                    SourceIcon::from_png(bytes.clone(), renderer.clone())
                        .unwrap()
                        .raster()
                        .unwrap()
                        .color
                } else {
                    let color = patina_activity_model::icon_color(bytes);
                    let image = Image::from_bytes(ImageFormat::Png, bytes.clone());
                    std::hint::black_box(image.to_image_data(renderer.clone()).unwrap());
                    color
                };
                colors.push(color);
            }
            eprintln!("png {variant} 48 icons {} us", start.elapsed().as_micros());
            assert!(colors.iter().all(Option::is_some));
            let digest = colors.iter().fold(0xcbf29ce484222325_u64, |hash, color| {
                (hash ^ u64::from(color.unwrap())).wrapping_mul(0x100000001b3)
            });
            assert_eq!(
                digest, 0x1f7744a99c4c3f21,
                "frozen palette for 48 alpha gradients"
            );
            for (bytes, actual) in fixtures.iter().zip(colors) {
                assert_eq!(actual, patina_activity_model::icon_color(bytes));
            }
        }
        assert!(SourceIcon::from_png(vec![0, 1, 2, 3], renderer).is_none());
    }
}
