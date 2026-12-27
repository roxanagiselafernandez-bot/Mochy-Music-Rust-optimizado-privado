// C doors into the phone's two audio engines, for src/audio/phone.rs.
// Takes the place of the two Android jni files; the engines are untouched.
#include <cstdio>
#include <cstring>
#include <cstdint>
#include <cstdio>
#include <string>
#include <vector>

#include "fx/engine.h"
#include "fx/model.h"
#include "fx/plugin.h"
#include "stage/engine.h"
#include "stage/hrtf.h"

extern "C" {

bool stage_hrtf(const uint8_t* data, size_t size) { return stage::loadHrtf(data, size); }
void stage_warm(int rate) { stage::hrtfFor(rate); }
void* stage_new(int rate, int channels) { return new stage::Engine(rate, channels); }
void stage_free(void* e) { delete static_cast<stage::Engine*>(e); }
void stage_set(void* e, const float* params, int count) { static_cast<stage::Engine*>(e)->setParams(params, count); }
bool stage_process(void* e, const int16_t* in, int16_t* out, int frames) {
    return static_cast<stage::Engine*>(e)->process(in, out, frames);
}
void stage_levels(const void* e, float* out) { static_cast<const stage::Engine*>(e)->levels(out); }
void stage_clear(void* e) { static_cast<stage::Engine*>(e)->clear(); }

void* mixer_new(int rate, int channels) { return new fx::Engine(rate, channels); }
void mixer_free(void* e) { delete static_cast<fx::Engine*>(e); }
void mixer_process(void* e, const int16_t* in, int16_t* out, int frames) {
    static_cast<fx::Engine*>(e)->process(in, out, frames);
}
void mixer_reset(void* e) { static_cast<fx::Engine*>(e)->reset(); }

void mixer_begin() { fx::Model::get().begin(); }
void mixer_bus(int id, bool song_in, int focus, uint32_t sends, bool master) {
    fx::Model::get().addBus(id, song_in, focus, sends, master);
}
// vars: the script's knob variables, one per line
void mixer_slot(int bus, uint64_t uid, const char* type, const char* source, const char* vars, uint32_t revision, const float* values, int count) {
    std::vector<std::string> names;
    for (const char* at = vars; *at != 0;) {
        const char* end = std::strchr(at, '\n');
        names.emplace_back(at, end ? static_cast<size_t>(end - at) : std::strlen(at));
        at = end ? end + 1 : at + std::strlen(at);
    }
    fx::Model::get().addSlot(bus, uid, type, source, names, revision, values, count);
}
// what's wrong with a script, empty when it builds; cut to fit
void mixer_check(const char* source, char* out, int size) {
    std::snprintf(out, static_cast<size_t>(size), "%s", fx::checkScript(source).c_str());
}
void mixer_commit(bool enabled) { fx::Model::get().commit(enabled); }

void mixer_control(int id, float gain_db, float pan, bool mute, bool solo) {
    if (id < 0 || id > fx::Master) return;
    fx::BusControl& c = fx::Model::get().bus[id];
    c.gainDb.store(gain_db);
    c.pan.store(pan);
    c.mute.store(mute);
    c.solo.store(solo);
}
void mixer_send(int from, int to, float level) {
    if (from < 0 || from >= fx::MaxBuses || to < 0 || to > fx::Master) return;
    fx::Model::get().send[from][to].store(level < 0 ? 0 : (level > 1 ? 1 : level));
}
void mixer_params(uint64_t uid, const float* values, int count) {
    if (auto control = fx::Model::get().control(uid)) control->set(values, count);
}
void mixer_metering(bool on) { fx::Model::get().metering.store(on); }
void mixer_peaks(float* out, int count) { fx::Model::get().readPeaks(out, count); }
void mixer_bypass(uint64_t uid, bool bypassed) {
    if (auto control = fx::Model::get().control(uid)) control->bypass.store(bypassed);
}

// the built-in effects and their knobs as json, the same shape the phone reads
const char* mixer_builtins() {
    static const std::string json = [] {
        auto text = [](const std::string& s) {
            std::string out = "\"";
            for (char c : s) {
                if (c == '"' || c == '\\') out += '\\';
                out += static_cast<unsigned char>(c) < 0x20 ? ' ' : c;
            }
            return out + "\"";
        };
        auto number = [](float v) {
            char buffer[32];
            std::snprintf(buffer, sizeof(buffer), "%.6g", static_cast<double>(v));
            return std::string(buffer);
        };
        std::string out = "[";
        for (const fx::PluginType& type : fx::builtinTypes()) {
            const fx::PluginInfo& info = type.info;
            if (out.size() > 1) out += ',';
            out += "{\"key\":" + text(info.id) + ",\"name\":" + text(info.name) + ",\"category\":" + text(info.category) + ",\"params\":[";
            for (size_t i = 0; i < info.params.size(); i++) {
                const fx::ParamInfo& p = info.params[i];
                out += std::string(i ? "," : "") + "{\"name\":" + text(p.name) + ",\"unit\":" + text(p.unit) + ",\"min\":" + number(p.min) +
                       ",\"max\":" + number(p.max) + ",\"def\":" + number(p.def) + ",\"scale\":" + std::to_string(static_cast<int>(p.scale)) +
                       ",\"choices\":" + text(p.choices) + "}";
            }
            out += "],\"presets\":[";
            for (size_t i = 0; i < info.presets.size(); i++) {
                out += std::string(i ? "," : "") + "{\"name\":" + text(info.presets[i].name) + ",\"values\":[";
                for (size_t v = 0; v < info.presets[i].values.size(); v++) out += std::string(v ? "," : "") + number(info.presets[i].values[v]);
                out += "]}";
            }
            out += "]}";
        }
        return out + "]";
    }();
    return json.c_str();
}

}
