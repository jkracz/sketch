//! Token colors in inline `<svg>` markup. usvg only reads literal colors, so each token goes
//! through it as a stand-in color. [`SvgColors::bind`] then swaps the stand-ins in the
//! imported layers for the tokens' colors and binds the layers to the tokens.

use crate::model::tokens::{closing_paren, var_name};
use crate::model::{Color, Node, Paint, TokenProp, TokenSet, TokenValue};

/// A color and, if it follows one, its token's id.
#[derive(Clone)]
pub struct ColorSource {
    pub color: Color,
    pub token: Option<String>,
}

pub struct SvgColors<'a> {
    tokens: &'a TokenSet,
    /// The token mode the markup shows, by name.
    mode: Option<&'a str>,
    /// Lowercase markup. A stand-in must not match a color the author wrote.
    markup: String,
    stand_ins: Vec<(Color, ColorSource)>,
    /// The stand-in for the text color around the `<svg>`.
    text: String,
    pub warnings: Vec<String>,
}

impl<'a> SvgColors<'a> {
    pub fn new(
        tokens: &'a TokenSet,
        mode: Option<&'a str>,
        markup: &str,
        text: ColorSource,
    ) -> SvgColors<'a> {
        let mut s = SvgColors {
            tokens,
            mode,
            markup: markup.to_ascii_lowercase(),
            stand_ins: Vec::new(),
            text: String::new(),
            warnings: Vec::new(),
        };
        s.text = s.stand_in(text);
        s
    }

    /// The text color around the `<svg>`, for the markup's root `color`.
    pub fn text(&self) -> &str {
        &self.text
    }

    fn stand_in(&mut self, source: ColorSource) -> String {
        if source.token.is_some()
            && let Some((c, _)) = (self.stand_ins.iter()).find(|(_, s)| s.token == source.token)
        {
            return c.to_hex();
        }
        let mut n = 0x5b_3e_d7u32;
        loop {
            let c = Color::rgb((n >> 16) as u8, (n >> 8) as u8, n as u8);
            let hex = c.to_hex();
            if !self.markup.contains(&hex) && self.stand_ins.iter().all(|(used, _)| *used != c) {
                self.stand_ins.push((c, source));
                return hex;
            }
            n = (n + 0x01_0b_35) & 0xff_ff_ff;
        }
    }

    /// Replace every `var()` that is an attribute's or a CSS property's value: colors with
    /// stand-ins, other properties with the token's value. usvg can't read
    /// `color="currentColor"`, so that becomes `inherit`, which means the same.
    pub fn resolve(&mut self, markup: &str) -> String {
        const CURRENT: &str = "currentColor";
        let mut out = String::with_capacity(markup.len());
        let mut rest = markup;
        while let Some(i) = [rest.find("var("), rest.find(CURRENT)]
            .into_iter()
            .flatten()
            .min()
        {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            if let Some(after) = tail.strip_prefix(CURRENT) {
                let inherits = property(&out) == Some("color");
                out.push_str(if inherits { "inherit" } else { CURRENT });
                rest = after;
                continue;
            }
            let Some(end) = closing_paren(tail) else {
                rest = tail;
                break;
            };
            let call = &tail[..=end];
            match property(&out) {
                Some(p @ ("fill" | "stroke" | "color" | "stop-color")) => {
                    let p = p.to_string();
                    out.push_str(&self.color(&p, call));
                }
                Some(_) => out.push_str(&self.tokens.expand_text(call, self.mode)),
                None => out.push_str(call),
            }
            rest = &tail[end + 1..];
        }
        out.push_str(rest);
        out
    }

    fn color(&mut self, property: &str, call: &str) -> String {
        let name = var_name(call).unwrap_or_default();
        let token = self.tokens.by_css_name(name);
        if let Some(t) = token
            && let Some(TokenValue::Color(color)) = self.tokens.resolve_in(&t.id, self.mode)
        {
            let token = Some(t.id.clone());
            return self.stand_in(ColorSource { color, token });
        }
        let inner = &call["var(".len()..call.len() - 1];
        if let Some((_, fallback)) = inner.split_once(',') {
            let fallback = fallback.trim();
            return match fallback.starts_with("var(") {
                true => self.color(property, fallback),
                false => fallback.to_string(),
            };
        }
        self.warn(format!(
            "<svg> {property}: {call} names no color token, so it shows the text color."
        ));
        self.text.clone()
    }

    fn warn(&mut self, w: String) {
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    /// The source a color read by usvg stands for, with the color's own alpha applied.
    fn source(&self, c: Color) -> Option<(Color, Option<String>)> {
        let (_, s) = (self.stand_ins.iter()).find(|(i, _)| (i.r, i.g, i.b) == (c.r, c.g, c.b))?;
        let mut color = s.color;
        color.a = (color.a as f64 * c.a as f64 / 255.0).round() as u8;
        Some((color, s.token.clone()))
    }

    pub fn bind(&mut self, n: &mut Node) {
        let mut tokens = Vec::new();
        let mut gradient = false;
        for p in &mut n.style.fills {
            match p {
                Paint::Solid { color } => {
                    if let Some((c, token)) = self.source(*color) {
                        tokens.extend(token.map(|t| (TokenProp::Fill, t, color.a)));
                        *color = c;
                    }
                }
                Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => {
                    for s in stops {
                        if let Some((c, token)) = self.source(s.color) {
                            gradient |= token.is_some();
                            s.color = c;
                        }
                    }
                }
                Paint::Image { .. } => {}
            }
        }
        if let Some(stroke) = &mut n.style.stroke
            && let Some((c, token)) = self.source(*stroke)
        {
            tokens.extend(token.map(|t| (TokenProp::Stroke, t, stroke.a)));
            *stroke = c;
        }
        if gradient {
            self.warn(
                "<svg>: gradient stops can't follow a token, so they keep its current color."
                    .into(),
            );
        }
        let paints = n.style.fills.len() + usize::from(n.style.stroke.is_some());
        for (prop, id, alpha) in tokens {
            if alpha < 255 {
                // A bound color must equal its token's, so the paint's opacity has to move to
                // the layer, which only works when the layer has no other paint.
                if paints > 1 {
                    self.warn(format!(
                        "<svg>: a shape with both a fill and a stroke can't follow a token on \
                         one with its own {0}-opacity, so the {0} keeps its current color.",
                        prop.key()
                    ));
                    continue;
                }
                n.style.opacity *= (alpha as f64 / 2.55).round() / 100.0;
                if let Some(v) = self.tokens.resolve_in(&id, self.mode) {
                    prop.write(n, &v);
                }
            }
            n.tokens.insert(prop, id);
        }
    }
}

/// The attribute or CSS property whose value starts where `before` ends, in `fill="` or
/// `fill: `.
fn property(before: &str) -> Option<&str> {
    let s = before.trim_end().trim_end_matches(['"', '\'']).trim_end();
    let s = s.strip_suffix(['=', ':'])?.trim_end();
    let start = s
        .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .map_or(0, |i| i + 1);
    Some(&s[start..]).filter(|p| !p.is_empty())
}
