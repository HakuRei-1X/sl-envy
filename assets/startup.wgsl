struct Splash {
    resolution: vec2f,
    seconds: f32,
    morph: f32,
    fade: vec4f,
};

@group(0) @binding(0)
var<uniform> splash: Splash;

@vertex
fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(p[i], 0.0, 1.0);
}

fn palette(value: f32) -> vec3f {
    let colors = array<vec3f, 5>(
        vec3f(0.42, 0.42, 0.42), vec3f(0.72, 0.72, 0.72),
        vec3f(0.96, 0.96, 0.96), vec3f(0.12, 0.12, 0.12),
        vec3f(0.5, 0.5, 0.5),
    );
    let hue = value - 5.0 * floor(value / 5.0);
    let i = u32(floor(hue)) % 5u;
    let f = fract(hue);
    return mix(colors[i], colors[(i + 1u) % 5u], f * f * (3.0 - 2.0 * f));
}

fn bands(q: vec2f, time: f32, soft: f32, rows: f32, offset: f32) -> vec3f {
    let morph = splash.morph;
    let y = q.y * rows * mix(1.0, 1.8, morph)
        + morph * 0.2 * sin(q.x * 2.4 - time * 0.17 + q.y * 1.1);
    let center = floor(y + 0.5);
    var color = vec3f(0.0);
    for (var j = -2; j <= 2; j += 1) {
        let i = center + f32(j);
        let direction = mix(4.0 * fract(i / 2.0) - 1.0, 1.0, morph);
        let phase = mix(0.25 * sin(time * 0.449), time * 0.111, morph);
        let u = q.x * mix(1.3, 2.5, morph) + direction * phase
            + morph * (i * 0.17 + 0.12 * sin(q.y * 3.0 + time * 0.2));
        let shape = mix(abs(fract(u) - 0.5) * 4.0 - 1.0, sin(6.2832 * u), morph);
        let amplitude = mix(0.5, 0.26 * (0.85 + 0.15 * sin(time * 0.31)), morph);
        let distance = y - i - amplitude * shape;
        let edge = abs(abs(distance) - 0.4);
        let hue = i * 0.8 + time * (5.0 / 45.0) + offset;
        let band = mix(palette(hue), palette(hue + 1.0), clamp(distance * 1.2 + 0.5, 0.0, 1.0));
        let fill = (1.0 - smoothstep(0.4 - 0.05 * soft, 0.4 + 0.05 * soft, abs(distance))) * 0.2;
        color += band * (fill + exp(-edge * 5.0 / soft) * 0.3 + exp(-edge * 18.0 / soft) * 0.45)
            + vec3f(0.957, 0.949, 0.973) * exp(-edge * 85.0 / soft) * 0.3 / soft;
    }
    return color;
}

@fragment
fn fragment(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let resolution = max(splash.resolution, vec2f(1.0));
    // The original startup shader runs in bottom-left-origin GL coordinates.
    let pixel = vec2f(pos.x, resolution.y - pos.y);
    let angle = -22.0 * 0.01745329252;
    let p = mat2x2f(vec2f(cos(angle), sin(angle)), vec2f(-sin(angle), cos(angle)))
        * ((pixel - 0.5 * resolution) / resolution.y);
    let time = splash.seconds;
    let layers = bands(p * 0.62 + vec2f(0.4, 0.2), time * 0.5, 3.0, 5.0, 2.5) * 0.5
        + bands(p, time, 1.0, 7.0, 0.0);
    let uv = pixel / resolution - 0.5;
    let color = vec3f(0.0627, 0.0627, 0.0784)
        + (1.0 - exp(-layers * 1.1)) * (1.0 - 0.35 * dot(uv, uv));
    let vignette = 1.0 - 0.40 * smoothstep(0.18, 0.72, length(uv));
    let center = uv * vec2f(2.5, 5.0);
    let title_shade = 1.0 - 0.67 * exp(-dot(center, center) * 1.9);
    let base = vec3f(0.06, 0.06, 0.06);
    let rgb = base + max(color - base, vec3f(0.0)) * vignette * title_shade;
    return vec4f(rgb * splash.fade.x, splash.fade.x);
}

