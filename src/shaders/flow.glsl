// What flow.comp and search.comp share. The two pictures are in `d`; the rest is found by the card, after the picture,
// and stays there from one picture of the display to the next.
layout(std430, binding = 0) readonly buffer Data { uint d[]; };
layout(std430, binding = 1) buffer Picture { uint picture[]; };
// at_*: positions of the two pictures in `d`. moves: start of the results in `picture`. pass: what to do now.
// t: moment between the two pictures, 0 to 1.
layout(push_constant) uniform Push { int width, s, at_a, at_b, moves, pass; float t; };

const int B = 8, H = 160, MAX = 568, BLOCKS = 71 * 20;
// After the movement of each GBA pixel: total of the differences, movement of each block as found, then corrected,
// pixels that do not move, outlines, and the two pictures at half size
const int SUM = MAX * H, FOUND = SUM + 1, HALF = FOUND + BLOCKS, STILL = HALF + BLOCKS, EDGE = STILL + MAX * H, SMALL = EDGE + MAX * H;

int cols() { return (width + B - 1) / B; }
int get(int at, ivec2 p) {
    int i = clamp(p.y, 0, H - 1) * width + clamp(p.x, 0, width - 1);
    return int(bitfieldExtract(d[at + (i >> 1)], (i & 1) * 16, 16));
}
int luma(int c) { return (c & 31) + 2 * (c >> 5 & 31) + (c >> 10 & 31); }
uint pack(ivec2 v) { return uint(v.x & 0xFFFF) | uint(v.y) << 16; }
ivec2 unpack(uint v) { return ivec2(bitfieldExtract(int(v), 0, 16), bitfieldExtract(int(v), 16, 16)); }
