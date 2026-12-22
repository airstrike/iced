// Colors enter as straight, linear-light RGBA in both storage paths.
override GRADIENT_WEB_COLORS: bool = false;
@group(1) @binding(0) var gradient_table: texture_2d<f32>;

struct GradientPage {
    count: u32,
    has_previous: u32,
    has_next: u32,
    padding: u32,
}
@group(1) @binding(1) var<uniform> gradient_page: GradientPage;

struct GradientStop {
    color: vec4<f32>,
    offset: f32,
}

struct GradientSample {
    // Straight, linear-light RGBA.
    color: vec4<f32>,
    // Whether the color changes around the sampled point.
    varies: bool,
}

fn gradient_texel(index: u32) -> vec4<f32> {
    let width = textureDimensions(gradient_table).x;
    return textureLoad(gradient_table, vec2<i32>(i32(index % width), i32(index / width)), 0);
}

fn table_stop(index: u32) -> GradientStop {
    let texel = index * 2u;
    return GradientStop(gradient_texel(texel), gradient_texel(texel + 1u).x);
}

fn gradient_offset(point: vec2<f32>, direction: vec4<f32>, kind: u32) -> f32 {
    let delta = point - direction.xy;
    if kind == 1u {
        return length(delta) / max(direction.z, 1e-10);
    }
    if kind == 2u {
        let angle = atan2(delta.y, delta.x) + 1.570796327 - direction.z;
        return fract(angle / 6.283185307);
    }
    let axis = direction.zw - direction.xy;
    let length_squared = dot(axis, axis);
    if length_squared == 0.0 {
        return 0.5;
    }
    return dot(delta, axis) / length_squared;
}

fn gradient_segment(t: f32, left: GradientStop, right: GradientStop) -> GradientSample {
    if t < left.offset {
        return GradientSample(left.color, false);
    }
    if t >= right.offset {
        return GradientSample(right.color, false);
    }
    let color = mix(left.color, right.color, (t - left.offset) / (right.offset - left.offset));
    return GradientSample(color, any(left.color != right.color));
}

fn gradient_sample(
    t: f32,
    first: vec4<f32>,
    second: vec4<f32>,
    offsets: vec2<f32>,
    base: u32,
    count: u32,
) -> GradientSample {
    if count == 0u {
        return GradientSample(vec4<f32>(0.0), false);
    }
    if count == 1u {
        return GradientSample(first, false);
    }
    if count == 2u {
        return gradient_segment(t, GradientStop(first, offsets.x), GradientStop(second, offsets.y));
    }

    // Adjacent texture pages share a stop. Only one page owns each point, including
    // geometry outside the padded ends of the ramp (shadows and borders included).
    let end = gradient_page.count;
    if gradient_page.has_previous != 0u && t < gradient_texel(base * 2u + 1u).x {
        discard;
    }
    if gradient_page.has_next != 0u && t >= gradient_texel((base + end - 1u) * 2u + 1u).x {
        discard;
    }
    // Upper bound makes the last authored stop at an equal offset own the boundary.
    var lo = 0u;
    var hi = end;
    loop {
        if lo >= hi { break; }
        let mid = lo + (hi - lo) / 2u;
        if gradient_texel((base + mid) * 2u + 1u).x <= t {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    if lo == 0u {
        return GradientSample(gradient_texel(base * 2u), false);
    }
    if lo == end {
        return GradientSample(gradient_texel((base + end - 1u) * 2u), false);
    }
    return gradient_segment(t, table_stop(base + lo - 1u), table_stop(base + lo));
}

fn encode_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(max(rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055,
                  rgb * 12.92, rgb <= vec3<f32>(0.0031308));
}

fn decode_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return select(pow((max(rgb, vec3<f32>(0.0)) + 0.055) / 1.055, vec3<f32>(2.4)),
                  rgb / 12.92, rgb <= vec3<f32>(0.04045));
}

// Less than half an 8-bit step either way, so a color that is a whole step
// stays what it is. The pattern is interleaved gradient noise (Jimenez, 2014).
// It depends on the pixel alone, so it holds still between frames.
fn dither(pixel: vec2<f32>) -> f32 {
    let noise = fract(52.9829189 * fract(dot(floor(pixel), vec2<f32>(0.06711056, 0.00583715))));
    return (noise - 0.5) / 255.0;
}

// `point` places the sample in the gradient and `pixel` on the target.
fn gradient_color(
    point: vec2<f32>,
    pixel: vec2<f32>,
    direction: vec4<f32>,
    descriptor: vec3<u32>,
    first: vec4<f32>,
    second: vec4<f32>,
    offsets: vec2<f32>,
) -> vec4<f32> {
    let t = gradient_offset(point, direction, descriptor.x);
    let shade = gradient_sample(t, first, second, offsets, descriptor.y, descriptor.z);
    let alpha = shade.color.a;
    var rgb = shade.color.rgb;
    // The target rounds encoded colors, so the noise belongs there: without it
    // a slow gradient shows every step as a band.
    if GRADIENT_WEB_COLORS || shade.varies {
        rgb = encode_srgb(rgb);
        if shade.varies {
            rgb = clamp(rgb + dither(pixel), vec3<f32>(0.0), vec3<f32>(1.0));
        }
        if !GRADIENT_WEB_COLORS {
            rgb = decode_srgb(rgb);
        }
    }
    return vec4<f32>(rgb * alpha, alpha);
}
