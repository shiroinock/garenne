// macOS の警告音(NSBeep)は、AppKit のいろいろな所から鳴る(受け手のいないキー・キーを受ける窓が無いときのキー・使えない状態のメニューのキー など)。鳴らす側を
// 1つずつふさぐと漏れるので、どこから鳴らしても最後に通る、AudioToolbox の関数を差し替える(dyld の __interpose。共有キャッシュの
// 中の AppKit からの呼び出しにも効くことを、macOS 26.6 で確かめた。効くのは、起動のときに読み込まれたときだけ)。
//
// アプリには繋がない。繋ぐと、人が使う Garenne.app でも音が消えるので。
#include "include/hush.h"
#include <AudioToolbox/AudioToolbox.h>
#include <dlfcn.h>
#include <execinfo.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static atomic_int count;

int garenne_hush(void) { return atomic_load(&count); }

__attribute__((constructor)) static void ready(void) {
    // このアプリが立てるもの(本体・シェル)には引き継がない
    unsetenv("DYLD_INSERT_LIBRARIES");
    fputs("BACKSTAGE 音を止める用意ができた\n", stderr);
}

/// 鳴らそうとした所を、呼び出しの元のほうの名前で書く(どのキーを、だれも受けなかったかの手がかり)
static void held(const char *what, SystemSoundID id) {
    atomic_fetch_add(&count, 1);
    char line[1024];
    size_t n = (size_t)snprintf(line, sizeof line, "BACKSTAGE 止めた 音 %s %u:", what, (unsigned)id);
    void *frames[16];
    int depth = backtrace(frames, 16);
    for (int i = 2; i < depth && n < sizeof line - 2; i++) {
        Dl_info at;
        if (!dladdr(frames[i], &at) || !at.dli_sname) continue;
        int more = snprintf(line + n, sizeof line - n, " < %s", at.dli_sname);
        if (more < 0 || (size_t)more >= sizeof line - n) { line[n] = 0; break; }
        n += (size_t)more;
    }
    // 1行を1度に書く(ほかの行と混ざらないように)
    fprintf(stderr, "%s\n", line);
}

static void alert(SystemSoundID id) { held("alert", id); }
static void sound(SystemSoundID id) { held("sound", id); }
static void alert_then(SystemSoundID id, void (^done)(void)) { held("alert", id); if (done) done(); }
static void sound_then(SystemSoundID id, void (^done)(void)) { held("sound", id); if (done) done(); }

#define INSTEAD(mine, theirs) \
    __attribute__((used, section("__DATA,__interpose"))) static struct { const void *a, *b; } swap_##mine = {(const void *)mine, (const void *)theirs}
INSTEAD(alert, AudioServicesPlayAlertSound);
INSTEAD(sound, AudioServicesPlaySystemSound);
INSTEAD(alert_then, AudioServicesPlayAlertSoundWithCompletion);
INSTEAD(sound_then, AudioServicesPlaySystemSoundWithCompletion);
