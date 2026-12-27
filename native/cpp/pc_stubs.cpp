// The phone can also load third-party effects, .so files built for Android.
// They cannot run here; these keep the rest of the mixer linking.
#include "native_plugin.h"

namespace fx {

const NativeType* findNative(const std::string&) { return nullptr; }
std::unique_ptr<NativePlugin> NativePlugin::create(const NativeType&, double, int, int) { return nullptr; }
NativePlugin::~NativePlugin() = default;
void NativePlugin::prepare(double, int) {}
void NativePlugin::reset() {}
void NativePlugin::update(const float*) {}
void NativePlugin::process(float*, float*, int) {}
int NativePlugin::latency() const { return 0; }
void NativePlugin::readMeters(float*) const {}
void NativePlugin::processAll(float**, int, int) {}
void NativePlugin::bitstream(const uint8_t*, int, int64_t) {}

}  // namespace fx
