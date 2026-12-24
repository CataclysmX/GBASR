#version 450
// The scenes of stage.rs seen from the side, and tracks, with the camera of the game. Those seen from above: show.frag.
layout(std430, binding = 0) readonly buffer Data { uint d[]; };
layout(std430, binding = 2) readonly buffer Colors { uint colors[]; };
layout(push_constant) uniform Push { int width, s, source, points, filt, info; float zoom, left, top, keep; int across, effects; };
layout(location = 0) out vec4 color;

const int W = 640, D = 384; // W and D of stage.rs, in pixels
const vec3 SKY = vec3(0.62, 0.78, 0.92);

uint word(int i) { return d[source + i]; }
vec3 rgb(uint c) { uint v = colors[c & 0x7FFF]; vec3 k = vec3(v >> 16 & 255, v >> 8 & 255, v & 255) / 255.0; return k * k; }

// Far pictures go on beyond the original screen, like in a mirror
uint far(vec2 p) {
    ivec2 q = ivec2(floor(p));
    int x = ((q.x % 480) + 480) % 480;
    return word(int(word(1)) + clamp(q.y, 0, 159) * 240 + (x < 240 ? x : 479 - x));
}

// Seen from the side: what is solid is thick, and stands in front of the far pictures
vec3 side(vec2 at, vec2 size) {
    const float DEEP = 18.0;
    vec2 eye = vec2(uintBitsToFloat(word(7)), uintBitsToFloat(word(8)));
    vec2 q = (at - size * 0.5) / size.y * 160.0;
    vec3 o = vec3(eye + vec2(120, 80 - 26), -300.0), r = normalize(vec3(eye + vec2(120, 80) + q, 0) - o);
    vec2 foot;
    int list = int(word(4)), n = int(word(5));
    for (int i = 0; i < n; i++) {
        int a = list + i * 8, w = int(word(a + 2)), h = int(word(a + 3));
        vec3 p = o + r * (-o.z / r.z); // as large as in the game
        ivec2 k = ivec2(floor(p.xy - vec2(uintBitsToFloat(word(a)), uintBitsToFloat(word(a + 1)) - float(h))));
        if (k.x < 0 || k.y < 0 || k.x >= w || k.y >= h) continue;
        uint v = word(int(word(a + 4)) + k.y * w + k.x);
        if (v == 0) continue;
        return rgb(v);
    }
    for (float z = 0.0; z < DEEP; z += 0.5) {
        ivec2 g = ivec2(floor((o + r * ((z - o.z) / r.z)).xy));
        if (any(lessThan(g, ivec2(0))) || g.x >= W || g.y >= D) continue;
        uint v = word(int(word(2)) + g.y * W + g.x);
        if (v == 0) continue;
        bool top = g.y > 0 && word(int(word(2)) + (g.y - 1) * W + g.x) == 0;
        return rgb(v) * (z == 0.0 ? 1.0 : top ? 1.25 : 0.45);
    }
    uint v = far(vec2(120, 80) + q);
    return v == 0 ? rgb(0) : rgb(v);
}

// A floor in perspective, with the camera of the game
uint floor_(vec2 p) {
    uint c = word(15);
    int tiles = 16 << (c >> 14 & 3), size = tiles * 8;
    ivec2 q = ivec2(floor(p));
    if ((c & 0x2000) != 0) q = q & (size - 1);
    else if (any(lessThan(q, ivec2(0))) || any(greaterThanEqual(q, ivec2(size)))) return 0;
    int e = int(c >> 8 & 31) * 0x800 + (q.y >> 3) * tiles + (q.x >> 3);
    int t = int(bitfieldExtract(word(int(word(2)) + (e >> 2)), (e & 3) * 8, 8));
    int a = int(c >> 2 & 3) * 0x4000 + t * 64 + (q.y & 7) * 8 + (q.x & 7);
    if (a >= 0x10000) return 0;
    uint i = bitfieldExtract(word(int(word(2)) + (a >> 2)), (a & 3) * 8, 8);
    return i == 0 ? 0 : word(int(word(3)) + int(i)) | 0x8000;
}

vec3 track(vec2 at, vec2 size) {
    vec2 eye = vec2(uintBitsToFloat(word(7)), uintBitsToFloat(word(8))), ahead = vec2(uintBitsToFloat(word(13)), uintBitsToFloat(word(14)));
    float height = uintBitsToFloat(word(10)), horizon = uintBitsToFloat(word(11)), focal = uintBitsToFloat(word(12));
    vec2 across = vec2(-ahead.y, ahead.x);
    vec2 q = (at - size * 0.5) / size.y * 160.0 + vec2(120, 80); // point of the original screen
    int list = int(word(4)), n = int(word(5));
    for (int i = 0; i < n; i++) {
        int a = list + i * 8, w = int(word(a + 2)), h = int(word(a + 3));
        ivec2 k = ivec2(floor(q - vec2(uintBitsToFloat(word(a)), uintBitsToFloat(word(a + 1)) - float(h))));
        if (k.x < 0 || k.y < 0 || k.x >= w || k.y >= h) continue;
        uint v = word(int(word(a + 4)) + k.y * w + k.x);
        if (v != 0) return rgb(v);
    }
    if (word(6) != 0 && q.x >= 0.0 && q.x < 240.0 && q.y >= 0.0 && q.y < 160.0) {
        uint v = word(int(word(6)) + int(q.y) * 240 + int(q.x));
        if (v != 0) return rgb(v);
    }
    float down = q.y - horizon;
    uint f = far(q);
    if (down < 0.5) return f != 0 ? rgb(f) : SKY;
    float one = height / down; // size of a pixel of the console there
    vec2 p = eye + ahead * focal * one + across * (q.x - 120.0) * one;
    // Average of what the window pixel covers: far lines do not shimmer
    float px = 160.0 / size.y;
    vec2 du = across * one * px, dv = ahead * focal * one / down * px;
    vec3 c = vec3(0); float all = 0.0;
    for (int j = 0; j < 4; j++) for (int i = 0; i < 4; i++) {
        uint v = floor_(p + du * (float(i) - 1.5) / 4.0 + dv * (float(j) - 1.5) / 4.0);
        if (v != 0) { c += rgb(v); all += 1.0; }
    }
    if (all == 0.0) return f != 0 ? rgb(f) : SKY;
    return c / all;
}

void main() {
    vec2 at = gl_FragCoord.xy, size = vec2(float(width) * zoom + left * 2.0, 160.0 * zoom + top * 2.0);
    color = vec4(0, 0, 0, 1);
    if (info >= 0) {
        ivec2 p = ivec2(floor((at - vec2(left, top)) / zoom * 2.0)) - 4;
        if (p.x >= 0 && p.y >= 0 && p.x < 168 && p.y < 49) {
            int i = p.y * 168 + p.x;
            color.rgb = vec3(bitfieldExtract(d[info + (i >> 1)], (i & 1) * 16, 16) == 0xFFFF ? 1.0 : 0.0);
            return;
        }
    }
    ivec2 u = ivec2(floor((at - vec2((size.x - 240.0 * zoom) * 0.5, top)) / zoom));
    if (word(0) != 2 && u.x >= 0 && u.y >= 0 && u.x < 240 && u.y < 160) { // on a track, sprites go in front of it
        uint v = word(6) == 0 ? 0 : word(int(word(6)) + u.y * 240 + u.x);
        if (v != 0) { color.rgb = sqrt(rgb(v)); return; }
    }
    vec3 c = word(0) == 1 ? side(at, size) : track(at, size);
    float fade = uintBitsToFloat(word(9));
    c = fade > 1.0 ? mix(c, vec3(1), fade - 1.0) : c * fade;
    color.rgb = sqrt(clamp(c, 0.0, 1.0));
}
