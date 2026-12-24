//! Nazwy SVG i MathML. HTML ignoruje wielkość liter, a te języki nie, więc trzeba ją odtworzyć.

use crate::tokenizer::Tag;
use rf_dom::Ns;

const SVG_TAGS: &str = "altGlyph altGlyphDef altGlyphItem animateColor animateMotion animateTransform clipPath feBlend \
feColorMatrix feComponentTransfer feComposite feConvolveMatrix feDiffuseLighting feDisplacementMap feDistantLight \
feDropShadow feFlood feFuncA feFuncB feFuncG feFuncR feGaussianBlur feImage feMerge feMergeNode feMorphology feOffset \
fePointLight feSpecularLighting feSpotLight feTile feTurbulence foreignObject glyphRef linearGradient radialGradient textPath";

const SVG_ATTRS: &str = "attributeName attributeType baseFrequency baseProfile calcMode clipPathUnits diffuseConstant \
edgeMode filterUnits glyphRef gradientTransform gradientUnits kernelMatrix kernelUnitLength keyPoints keySplines \
keyTimes lengthAdjust limitingConeAngle markerHeight markerUnits markerWidth maskContentUnits maskUnits numOctaves \
pathLength patternContentUnits patternTransform patternUnits pointsAtX pointsAtY pointsAtZ preserveAlpha \
preserveAspectRatio primitiveUnits refX refY repeatCount repeatDur requiredExtensions requiredFeatures \
specularConstant specularExponent spreadMethod startOffset stdDeviation stitchTiles surfaceScale systemLanguage \
tableValues targetX targetY textLength viewBox viewTarget xChannelSelector yChannelSelector zoomAndPan";

fn fix_case(name: &mut String, list: &str) {
    if let Some(right) = list.split(' ').find(|s| s.eq_ignore_ascii_case(name)) {
        *name = right.to_owned();
    }
}

pub fn adjust(tag: &mut Tag, ns: Ns) {
    let attrs = match ns {
        Ns::Html | Ns::Other => return,
        Ns::Svg => {
            fix_case(&mut tag.name, SVG_TAGS);
            SVG_ATTRS
        }
        Ns::MathMl => "definitionURL",
    };
    for (name, _) in &mut tag.attrs {
        fix_case(name, attrs);
    }
}

/// Znaczniki HTML, które przerywają SVG lub MathML.
pub fn breaks_out(tag: &Tag) -> bool {
    const TAGS: &str = "b big blockquote body br center code dd div dl dt em embed h1 h2 h3 h4 h5 h6 head hr i img li \
listing menu meta nobr ol p pre ruby s small span strong strike sub sup table tt u ul var";
    TAGS.split(' ').any(|t| t == tag.name)
        || tag.name == "font" && ["color", "face", "size"].iter().any(|a| tag.attr(a).is_some())
}
