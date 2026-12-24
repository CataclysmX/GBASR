#version 450
// Last steps before the display, as in screen.rs: filters, colors, size of the window, information.
layout(std430, binding = 0) readonly buffer Data { uint d[]; };
layout(std430, binding = 1) readonly buffer Picture { uint picture[]; };
layout(std430, binding = 2) readonly buffer Colors { uint colors[]; };
// `deep`: position in `d` of what stage.rs found, or -1.
// `source`: position in `d` of a picture of the processor, `points` per GBA pixel, or -1. `s`: points per GBA pixel
// once enlarged. `zoom`: window pixels per GBA pixel.
// What the screen still shows, 10 bits per color, for each point of a window `across` wide. keep: what is left of it;
// 0 to start again, negative without this effect.
layout(std430, binding = 3) buffer Trail { uint trail[]; };
layout(push_constant) uniform Push { int width, s, source, points, filt, info; float zoom, left, top, keep; int across, clouds, deep; };
layout(location = 0) out vec4 color;

int get(ivec2 p) {
    if (source < 0) return int(picture[p.y * width * s + p.x]) & 0x7FFF;
    p = p * points / s;
    int i = p.y * width * points + p.x;
    return int(bitfieldExtract(d[source + (i >> 1)], (i & 1) * 16, 16)) & 0x7FFF;
}

int rounded(ivec2 p) {
    int v = get(p);
    int r = int(floor(float(s) * 0.62 + 0.5)), k = max(r * 5 / 7, 1), q = k / 2 + 1;
    if (filt != 1 || s <= 2 || p.x < r || p.y < r || p.x + r >= width * s || p.y + r >= 160 * s) return v;
    const ivec2 near[13] = ivec2[13](ivec2(0), ivec2(r, 0), ivec2(-r, 0), ivec2(0, r), ivec2(0, -r), ivec2(k, k), ivec2(k, -k), ivec2(-k, k),
        ivec2(-k, -k), ivec2(q, 0), ivec2(-q, 0), ivec2(0, q), ivec2(0, -q));
    int c[13];
    c[0] = v;
    bool flat_ = true;
    for (int i = 1; i < 9; i++) { c[i] = get(p + near[i]); flat_ = flat_ && c[i] == v; }
    if (flat_) return v;
    for (int i = 9; i < 13; i++) c[i] = get(p + near[i]);
    int best = 0, most = v;
    for (int i = 0; i < 9; i++) {
        if (i > 0 && c[i] == most) continue;
        int n = 0;
        for (int j = 0; j < 13; j++) n += int(c[j] == c[i]);
        if (n > best) { best = n; most = c[i]; }
    }
    return most;
}

vec3 point(ivec2 p) {
    uint c = colors[rounded(p) & 0x7FFF];
    vec3 v = vec3(c >> 16 & 255, c >> 8 & 255, c & 255) / 255.0;
    return filt == 2 && s > 2 && (p.x % s == s - 1 || p.y % s == s - 1) ? v * 0.75 : v;
}

bool plain = true; // nothing to light up here
void draw() {
    vec2 at = gl_FragCoord.xy - 0.5 - vec2(left, top); // corner of the window pixel, in the picture
    color = vec4(0, 0, 0, 1);
    vec2 size = vec2(width, 160) * zoom;
    if (at.x < -0.5 || at.y < -0.5 || at.x >= size.x - 0.5 || at.y >= size.y - 0.5) return;
    if (info >= 0) {
        ivec2 p = ivec2(floor((at + 0.5) / zoom * 2.0)) - 4;
        if (p.x >= 0 && p.y >= 0 && p.x < 168 && p.y < 49) {
            int i = p.y * 168 + p.x;
            color.rgb = vec3(bitfieldExtract(d[info + (i >> 1)], (i & 1) * 16, 16) == 0xFFFF ? 1.0 : 0.0);
            return;
        }
    }
    plain = false;
    // Average of the points under the window pixel, so that points of unequal sizes do not make movements shake
    vec2 a = max(at * float(s) / zoom, 0.0), b = min((at + 1.0) * float(s) / zoom, vec2(width, 160) * float(s));
    // Blur: each GBA pixel runs into its neighbors, SPREAD in screen.rs
    if (filt == 3) {
        a = max(a - 0.4 * float(s), 0.0);
        b = min(b + 0.4 * float(s), vec2(width, 160) * float(s));
        // From 5 window pixels per GBA pixel, this is less than a GBA pixel wide: with the same color in the four corners,
        // there is no other inside
        ivec2 p = ivec2(floor(a + 0.001)), q = ivec2(ceil(b - 0.001)) - 1;
        int c = get(p);
        if (zoom >= 5.0 && c == get(q) && c == get(ivec2(p.x, q.y)) && c == get(ivec2(q.x, p.y))) { color.rgb = point(p); return; }
    }
    vec3 sum = vec3(0);
    float all = 0.0;
    for (int y = int(floor(a.y + 0.001)); float(y) < b.y - 0.001; y++) {
        float h = min(b.y, float(y + 1)) - max(a.y, float(y));
        for (int x = int(floor(a.x + 0.001)); float(x) < b.x - 0.001; x++) {
            float w = h * (min(b.x, float(x + 1)) - max(a.x, float(x)));
            sum += point(ivec2(x, y)) * w;
            all += w;
        }
    }
    color.rgb = sum / max(all, 1e-6);
}

const int INFO = 2, SPRITE = 8;
// What draw.comp knows about a point, 0 for the pictures that it did not draw
int about(vec2 p) {
    if (source >= 0) return 0;
    ivec2 i = clamp(ivec2(p), ivec2(0), ivec2(width, 160) * s - 1);
    return int(picture[i.y * width * s + i.x] >> 16);
}
const int W = 640, D = 384; // W and D of stage.rs, in pixels
uint word(int i) { return d[deep + i]; }
const uint UNKNOWN = 0xFFFFFFFFu;
uint world(ivec2 p) {
    if (any(lessThan(p, ivec2(0))) || p.x >= W || p.y >= D) return 0;
    return word(int(word(2)) + p.y * W + p.x);
}
// What stands at a point of the world, 0 for the ground: 1 + distance to its foot, then length of its shadow (8 bits each)
uint standing(ivec2 p) { uint v = world(p); return (v & 255u) == 0 ? 0 : v; }
const vec2 SUN = vec2(-1, 0.37); // where the light comes from, on the ground
// Light at a point of the ground: the shadow of the scenery follows its outline, always the same way, and is soft at its end
float scenery(vec2 q) {
    float dark = 0.0;
    for (int i = -2; i <= 2; i++) {
        vec2 o = q + vec2(0.35, 0.94) * float(i) * 0.6;
        for (float t = 0.7; t < 16.0; t += 1.0) {
            uint v = standing(ivec2(floor(o + SUN * t)));
            float far = float(v >> 8);
            if (v != 0 && v != UNKNOWN && t < far) { dark += 1.0 - smoothstep(far * 0.5, far, t); break; }
        }
    }
    return 1.0 - dark / 5.0;
}

bool people(vec3 o, vec3 r) {
    int list = int(word(4)), n = int(word(5));
    for (int i = 0; i < n; i++) {
        int a = list + i * 8;
        float x = uintBitsToFloat(word(a)), y = uintBitsToFloat(word(a + 1));
        int w = int(word(a + 2)), h = int(word(a + 3));
        float u = (y - 2.0 - o.y) / r.y;
        if (u < 0.01) continue;
        vec3 p = o + r * u;
        int px = int(floor(p.x - x)), py = h - 1 - int(floor(p.z));
        if (px < 0 || py < 0 || px >= w || py >= h) continue;
        if (word(int(word(a + 4)) + py * w + px) != 0) return true;
    }
    return false;
}

// How much it bulges: more and more from the edge of the object to its middle
float bulge(vec2 p) {
    p -= 0.5;
    vec2 f = fract(p);
    float h[4];
    for (int i = 0; i < 4; i++) {
        ivec2 q = clamp(ivec2(floor(p)) + ivec2(i & 1, i >> 1), ivec2(0), ivec2(W, D) - 1);
        h[i] = uintBitsToFloat(word(int(word(11)) + q.y * W + q.x));
    }
    return mix(mix(h[0], h[1], f.x), mix(h[2], h[3], f.x), f.y);
}

float hash(ivec2 p) { uint h = uint(p.x & 1023) * 374761393u + uint(p.y & 1023) * 668265263u; h = (h ^ (h >> 13)) * 1274126177u; return float(h >> 8 & 0xFFFFu) / 65535.0; }
float noise(vec2 p) {
    ivec2 i = ivec2(floor(p));
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + ivec2(1, 0)), f.x), mix(hash(i + ivec2(0, 1)), hash(i + 1), f.x), f.y);
}
// How much the clouds hide the sun at a point of the ground, 0 to 1. They change slowly while the wind takes them
float cloud(vec2 p) {
    float wind = uintBitsToFloat(word(14));
    p = (p - vec2(11, 4) * wind) / vec2(110, 80);
    float n = noise(p) * 0.55 + noise(p * 2.1 + wind * 0.02 + 17.0) * 0.28 + noise(p * 4.3 - wind * 0.03 + 53.0) * 0.17;
    return smoothstep(0.46, 0.64, n);
}

// Lights the picture of the game with what stage.rs found: shadows, and round shapes.
void relief() {
    vec2 at = (gl_FragCoord.xy - vec2(left, top)) / zoom;
    int what = about(at * float(s));
    if ((what & INFO) != 0) return;
    vec2 q = at - vec2(float(width - 240) * 0.5, 0) + vec2(uintBitsToFloat(word(7)), uintBitsToFloat(word(8)));
    ivec2 g = ivec2(floor(q));
    if (any(lessThan(g, ivec2(0))) || g.x >= W || g.y >= D) return;
    uint v = standing(g);
    bool only = (clouds & 2) != 0; // the clouds, without the 3D view
    if (v == UNKNOWN && !only) return;
    float shade = 1.0, sun = 1.0;
    if ((what & SPRITE) != 0) {
        // Clouds hide the sun for the whole character. The other shadows do not: it would go dark at once, then clear again
        for (int i = 0, n = int(word(5)); i < n; i++) {
            int a = int(word(4)) + i * 8;
            vec2 foot = vec2(uintBitsToFloat(word(a)), uintBitsToFloat(word(a + 1)));
            float w = float(word(a + 2)), h = float(word(a + 3));
            if (q.x >= foot.x && q.x < foot.x + w && q.y < foot.y && q.y >= foot.y - h) { q = foot + vec2(w * 0.5, -1.0); break; }
        }
    } else if (!only) {
        if (v != 0) {
            float dx = bulge(q + vec2(1.2, 0)) - bulge(q - vec2(1.2, 0)), dy = bulge(q + vec2(0, 1.2)) - bulge(q - vec2(0, 1.2));
            shade = (1.0 + clamp((dx + dy) * 0.3, -0.3, 0.3)) * (0.88 + 0.12 * smoothstep(0.0, 10.0, float(v & 255)));
        } else {
            sun = scenery(q);
            // Water: the trees and houses behind it, with small waves
            uint m = world(ivec2(floor(q + vec2(sin(q.y * 0.9 + q.x * 0.15 + uintBitsToFloat(word(14)) * 1.6) * 0.8, 0))));
            uint c = colors[m >> 16 & 0x7FFF];
            if (world(g) != 0 && (m & 255u) == 0) color.rgb = mix(color.rgb, vec3(c >> 16 & 255, c >> 8 & 255, c & 255) / 255.0, float(m >> 8 & 255u) / 255.0);
        }
        // The sun is not a point: soft edges
        float hid = 0.0;
        for (int i = 0; i < 6; i++) {
            float a = float(i) * 1.0472;
            hid += float(people(vec3(q, 0.05), vec3(-1.0 + cos(a) * 0.1, 0.37 + sin(a) * 0.05, 1.3 + sin(a) * 0.1)));
        }
        sun = min(sun, 1.0 - hid / 6.0);
    }
    // Under a cloud, the other shadows fade
    if ((clouds & 1) != 0 && word(15) != 0) sun *= 1.0 - 0.5 * cloud(q + vec2(uintBitsToFloat(word(12)), uintBitsToFloat(word(13))));
    color.rgb = clamp(color.rgb * shade * mix(vec3(0.6, 0.63, 0.74), only ? vec3(1) : vec3(1.06, 1.04, 0.99), sun), 0.0, 1.0);
}

void main() {
    draw();
    if (deep >= 0 && !plain) relief();
    if (keep < 0.0) return;
    // As in screen.rs
    int i = int(gl_FragCoord.y) * across + int(gl_FragCoord.x), k = int(round(keep * 256.0));
    ivec3 a = ivec3(round(color.rgb * 1023.0)), b = ivec3(trail[i] >> 20, trail[i] >> 10 & 1023, trail[i] & 1023);
    if (k > 0) a = a * (256 - k) + b * k + ivec3(greaterThan(a, b)) * 255 >> 8;
    trail[i] = uint(a.r << 20 | a.g << 10 | a.b);
    color.rgb = vec3(a) / 1023.0;
}
