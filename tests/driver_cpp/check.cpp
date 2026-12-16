// Runs settings bytes written by CurvePaw through Raw Accel's own validation and
// math, then prints the sensitivity it would apply at each speed.
#define _USE_MATH_DEFINES
#include <math.h>
#include <stdio.h>
#include <utility>
#include <vector>
#define __forceinline inline __attribute__((always_inline))
#define _copysign copysign
#include <rawaccel.hpp>
namespace ra = rawaccel;
#include <rawaccel-validate.hpp>
using namespace rawaccel;

int main(int argc, char** argv) {
    FILE* f = fopen(argv[1], "rb");
    std::vector<unsigned char> b(1 << 20);
    b.resize(fread(b.data(), 1, b.size(), f));
    auto& base = *reinterpret_cast<io_base*>(b.data());
    size_t want = sizeof(io_base) + base.modifier_data_size * sizeof(modifier_settings) + base.device_data_size * sizeof(device_settings);
    if (want != b.size()) { printf("size %zu, driver wants %zu\n", b.size(), want); return 2; }
    auto& m = *reinterpret_cast<modifier_settings*>(b.data() + sizeof(io_base));
    auto v = valid(m.prof, [](const char* e) { printf("rejected: %s\n", e); });
    if (!v) return 3;
    device_settings d; d.config = base.default_dev_cfg;
    if (!valid(d, [](const char* e) { printf("rejected: %s\n", e); })) return 4;
    // Values worked out ahead of time must match what the driver's library makes.
    modifier_settings again; again.prof = m.prof; init_data(again);
    auto& x = reinterpret_cast<lookup&>(again.data.accel_x); auto& y = reinterpret_cast<lookup&>(m.data.accel_x);
    if (x.size != y.size || x.velocity != y.velocity || again.data.rot_direction.x != m.data.rot_direction.x || again.data.rot_direction.y != m.data.rot_direction.y) { printf("precomputed data differs\n"); return 5; }
    if (!base.default_dev_cfg.set_extra_info || base.default_dev_cfg.disable) return 6;
    modifier mod(m); speed_processor sp; sp.init(m.prof.speed_processor_args);
    for (double s = 0.05; s < 300; s *= 1.07) {
        vec2d in = { s * 0.6, s * -0.8 };
        mod.modify(in, sp, m, 1, 1);
        printf("%.17g %.17g\n", s, magnitude(in) / s);
    }
}
