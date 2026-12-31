//! Emoji made of shapes with gradients: version 1 of a font's COLR table. The library that
//! draws the other glyphs leaves these blank.
use cosmic_text::skrifa::color::{Brush, Color, ColorPainter, ColorStop, CompositeMode, Extend};
use cosmic_text::skrifa::instance::{LocationRef, Size};
use cosmic_text::skrifa::outline::{DrawSettings, OutlinePen};
use cosmic_text::skrifa::raw::types::{BoundingBox, Point as Spot};
use cosmic_text::skrifa::{color::Transform as Turn, FontRef, GlyphId, MetadataProvider};
use cosmic_text::{CacheKey, FontSystem, Placement, SwashCache, SwashContent, SwashImage};
use tiny_skia::{
    BlendMode, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point,
    RadialGradient, Rect, Shader, SpreadMode, Transform,
};

/// Draws an emoji that came out blank, and puts it where it is looked for next time.
pub fn fill_in(fs: &FontSystem, cache: &mut SwashCache, key: CacheKey) {
    if fs.db().face(key.font_id).is_none_or(|f| f.families.iter().all(|n| n.0 != crate::text::EMOJI_FONT)) {
        return;
    }
    let drawn = fs.db().with_face_data(key.font_id, |data, index| {
        let font = FontRef::from_index(data, index).ok()?;
        draw(&font, GlyphId::new(key.glyph_id.into()), f32::from_bits(key.font_size_bits))
    });
    if let Some(image) = drawn.flatten() {
        cache.image_cache.insert(key, Some(image));
    }
}

fn draw(font: &FontRef, glyph: GlyphId, size: f32) -> Option<SwashImage> {
    let glyph_at = font.color_glyphs().get(glyph)?;
    let units = font.metrics(Size::unscaled(), LocationRef::default()).units_per_em as f32;
    let k = size / units;
    let b = glyph_at.bounding_box(LocationRef::default(), Size::unscaled()).unwrap_or(BoundingBox {
        x_min: -0.1 * units,
        y_min: -0.3 * units,
        x_max: 1.4 * units,
        y_max: 1.1 * units,
    });
    let (left, top) = ((b.x_min * k).floor(), (b.y_max * k).ceil());
    let (w, h) = ((b.x_max * k).ceil() - left, top - (b.y_min * k).floor());
    if !(1.0..=2048.0).contains(&w) || !(1.0..=2048.0).contains(&h) {
        return None;
    }
    let mut p = Painter {
        font,
        colors: font.color_palettes().get(0).map(|p| p.colors().to_vec()).unwrap_or_default(),
        turns: vec![Transform::from_row(k, 0.0, 0.0, -k, -left, top)],
        clips: vec![],
        layers: vec![(Pixmap::new(w as u32, h as u32)?, BlendMode::SourceOver)],
    };
    glyph_at.paint(LocationRef::default(), &mut p).ok()?;
    let data = p.layers.first()?.0.pixels().iter().flat_map(|c| {
        let c = c.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    let mut image = SwashImage::new();
    image.content = SwashContent::Color;
    image.placement = Placement { left: left as i32, top: top as i32, width: w as u32, height: h as u32 };
    image.data = data.collect();
    Some(image)
}

struct Painter<'a> {
    font: &'a FontRef<'a>,
    colors: Vec<Color>,
    turns: Vec<Transform>,
    /// What each clip leaves of the one before it.
    clips: Vec<Option<Mask>>,
    layers: Vec<(Pixmap, BlendMode)>,
}

struct Pen(PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a, b, x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, b, c, d, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn turn(t: Turn) -> Transform {
    Transform::from_row(t.xx, t.yx, t.xy, t.yy, t.dx, t.dy)
}

fn point(p: Spot<f32>) -> Point {
    Point::from_xy(p.x, p.y)
}

impl Painter<'_> {
    fn now(&self) -> Transform {
        self.turns.last().copied().unwrap_or_default()
    }

    fn shape(&self, glyph: GlyphId) -> Option<Path> {
        let mut pen = Pen(PathBuilder::new());
        let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
        self.font.outline_glyphs().get(glyph)?.draw(settings, &mut pen).ok()?;
        pen.0.finish()
    }

    fn color(&self, index: u16, alpha: f32) -> tiny_skia::Color {
        // The highest number means the colour of the text.
        let c = self.colors.get(index as usize).copied();
        let (r, g, b, a) = c.map_or((0, 0, 0, 255), |c| (c.red, c.green, c.blue, c.alpha));
        let mut c = tiny_skia::Color::from_rgba8(r, g, b, a);
        c.apply_opacity(alpha);
        c
    }

    fn shader(&self, brush: &Brush, t: Transform) -> Option<Shader<'static>> {
        let spread = |e: &Extend| match e {
            Extend::Repeat => SpreadMode::Repeat,
            Extend::Reflect => SpreadMode::Reflect,
            _ => SpreadMode::Pad,
        };
        let stops = |s: &[ColorStop], place: &dyn Fn(f32) -> f32| {
            let mut v: Vec<_> = s.iter().map(|s| (place(s.offset), self.color(s.palette_index, s.alpha))).collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v.into_iter().map(|(at, c)| GradientStop::new(at, c)).collect::<Vec<_>>()
        };
        let last = |s: &[ColorStop]| s.last().map(|s| Shader::SolidColor(self.color(s.palette_index, s.alpha)));
        match brush {
            Brush::Solid { palette_index, alpha } => Some(Shader::SolidColor(self.color(*palette_index, *alpha))),
            Brush::LinearGradient { p0, p1, color_stops, extend } => {
                LinearGradient::new(point(*p0), point(*p1), stops(color_stops, &|o| o), spread(extend), t)
                    .or_else(|| last(color_stops))
            }
            Brush::RadialGradient { c0, r0, c1, r1, color_stops, extend } => {
                // Here it begins as a point, so the inner circle becomes a place on the way.
                let (r, from, to) = if r1 >= r0 { (*r1, *c0, *c1) } else { (*r0, *c1, *c0) };
                let place = |o: f32| (r0 + o * (r1 - r0)) / r;
                RadialGradient::new(point(from), point(to), r, stops(color_stops, &place), spread(extend), t)
                    .or_else(|| last(color_stops))
            }
            // Around a point: rare, and one colour of it is close enough at this size.
            Brush::SweepGradient { color_stops, .. } => last(color_stops),
        }
    }

    fn paint(&mut self, path: &Path, at: Transform, brush: &Brush, under: Transform) {
        // The colours go through the same transform as the path, so theirs is told from it.
        let Some(back) = at.invert() else { return };
        let Some(shader) = self.shader(brush, back.pre_concat(under)) else { return };
        let paint = Paint { shader, anti_alias: true, ..Default::default() };
        let clip = self.clips.last();
        if matches!(clip, Some(None)) {
            return;
        }
        if let Some((to, _)) = self.layers.last_mut() {
            to.fill_path(path, &paint, FillRule::Winding, at, clip.and_then(Option::as_ref));
        }
    }

    fn clip(&mut self, path: Option<Path>) {
        let size = self.layers.first().map_or((1, 1), |l| (l.0.width(), l.0.height()));
        let t = self.now();
        let mask = path.and_then(|p| match self.clips.last() {
            Some(None) => None,
            Some(Some(m)) => {
                let mut m = m.clone();
                m.intersect_path(&p, FillRule::Winding, true, t);
                Some(m)
            }
            None => {
                let mut m = Mask::new(size.0, size.1)?;
                m.fill_path(&p, FillRule::Winding, true, t);
                Some(m)
            }
        });
        self.clips.push(mask);
    }
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, t: Turn) {
        self.turns.push(self.now().pre_concat(turn(t)));
    }
    fn pop_transform(&mut self) {
        self.turns.pop();
    }
    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let shape = self.shape(glyph);
        self.clip(shape);
    }
    fn push_clip_box(&mut self, b: BoundingBox<f32>) {
        self.clip(Rect::from_ltrb(b.x_min, b.y_min, b.x_max, b.y_max).map(PathBuilder::from_rect));
    }
    fn pop_clip(&mut self) {
        self.clips.pop();
    }
    fn fill(&mut self, brush: Brush<'_>) {
        let Some((w, h)) = self.layers.first().map(|l| (l.0.width() as f32, l.0.height() as f32)) else { return };
        let Some(all) = Rect::from_ltrb(0.0, 0.0, w, h) else { return };
        self.paint(&PathBuilder::from_rect(all), Transform::identity(), &brush, self.now());
    }
    fn fill_glyph(&mut self, glyph: GlyphId, brush_turn: Option<Turn>, brush: Brush<'_>) {
        let Some(shape) = self.shape(glyph) else { return };
        let at = self.now();
        self.paint(&shape, at, &brush, brush_turn.map_or(at, |t| at.pre_concat(turn(t))));
    }
    fn push_layer(&mut self, mode: CompositeMode) {
        let Some((w, h)) = self.layers.first().map(|l| (l.0.width(), l.0.height())) else { return };
        if let Some(p) = Pixmap::new(w, h) {
            self.layers.push((p, blend(mode)));
        }
    }
    fn pop_layer(&mut self) {
        if self.layers.len() < 2 {
            return;
        }
        let Some((top, mode)) = self.layers.pop() else { return };
        let Some((to, _)) = self.layers.last_mut() else { return };
        let paint = PixmapPaint { blend_mode: mode, ..Default::default() };
        let clip = self.clips.last().and_then(Option::as_ref);
        to.draw_pixmap(0, 0, top.as_ref(), &paint, Transform::identity(), clip);
    }
}

fn blend(m: CompositeMode) -> BlendMode {
    match m {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}
