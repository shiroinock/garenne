/* 呼ばれた回数と、口・ファイルを通ったバイトを数える小さな部品。測るための組み立てにだけつなぐ(配る物には入らない)。
 *
 * rustc の -Zinstrument-mcount は、リポジトリのコードのどの関数の頭でも mcount() を呼ばせる。ここでは、
 *   - 呼ばれた関数が、名前のある関数か(表で引く。クロージャは数えない)
 *   - 積まれた枠をさかのぼって、いちばん近いリポジトリの関数はどれか(標準や外の部品の中は飛ばす)
 * の組ごとに、回数を1つ足す。
 *
 * 置き場は組み立てのときに決める(TRAFFIC_DIR)。試験は子の環境を空にするので、環境変数では渡せない。
 * 表はファイルを共有で写したもので、本体が SIGKILL で止められても、それまでの数が残る。
 */
#define _GNU_SOURCE
#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <link.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#define CALLS (1u << 17)
#define FLOWS 1024u
#define NAMED 1u /* 名前のある関数(ほかは、クロージャとマクロの書き出したもの) */

struct range { uint64_t from, to; uint32_t index, flags; };
struct call { _Atomic uint64_t key, count; };
/* 向き:0 読む 1 書く。側:0 ファイル 1 口を待つ側 2 口につなぐ側 */
struct flow { _Atomic uint32_t state; uint32_t who, dir, side; _Atomic uint64_t count, bytes, lines, most; char path[144]; };
struct table {
    char magic[8], build[48];
    uint64_t pid, parent;
    _Atomic uint64_t lost, orphans, untabled; /* lost は、表に入りきらなかった数 */
    char exe[256];
    struct call calls[CALLS];
    struct flow flows[FLOWS];
};

static struct table *out;
static const struct range *map;
static size_t ranges;
static uint64_t base;
static char build[48];
static _Atomic uint64_t skip[8192]; /* 数えないと分かった番地(標準の総称の関数など)。何度も引かないため */
static __thread uint64_t stack_top;
static __thread int busy;

static int find_build(struct dl_phdr_info *p, size_t n, void *x) {
    (void)n, (void)x;
    base = p->dlpi_addr;
    for (int i = 0; i < p->dlpi_phnum; i++) {
        if (p->dlpi_phdr[i].p_type != PT_NOTE) continue;
        const char *at = (const char *)(base + p->dlpi_phdr[i].p_vaddr), *end = at + p->dlpi_phdr[i].p_memsz;
        while (at + sizeof(ElfW(Nhdr)) < end) {
            const ElfW(Nhdr) *h = (const void *)at;
            const unsigned char *d = (const void *)(at + sizeof *h + ((h->n_namesz + 3) & ~3u));
            if (h->n_type == NT_GNU_BUILD_ID && !build[0])
                for (unsigned k = 0; k < h->n_descsz && k < 20; k++) snprintf(build + 2 * k, 3, "%02x", d[k]);
            at = (const char *)d + ((h->n_descsz + 3) & ~3u);
        }
    }
    return 1; /* はじめの1つ(実行ファイル)だけ */
}

__attribute__((constructor)) static void start(void) {
    char name[512];
    struct stat st;
    struct timespec now;
    dl_iterate_phdr(find_build, NULL);
    snprintf(name, sizeof name, "%s/maps/%s", TRAFFIC_DIR, build);
    int fd = open(name, O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        if (!fstat(fd, &st) && st.st_size) {
            void *m = mmap(NULL, st.st_size, PROT_READ, MAP_SHARED, fd, 0);
            if (m != MAP_FAILED) map = m, ranges = st.st_size / sizeof *map;
        }
        close(fd);
    }
    clock_gettime(CLOCK_REALTIME, &now);
    snprintf(name, sizeof name, "%s/raw/%d-%lld%09ld", TRAFFIC_DIR, getpid(), (long long)now.tv_sec, now.tv_nsec);
    fd = open(name, O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (fd < 0) return;
    if (!ftruncate(fd, sizeof *out)) {
        struct table *t = mmap(NULL, sizeof *out, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        if (t != MAP_FAILED) {
            memcpy(t->magic, "TRAFFIC1", 8);
            memcpy(t->build, build, sizeof build);
            t->pid = getpid(), t->parent = getppid();
            if (readlink("/proc/self/exe", t->exe, sizeof t->exe - 1) < 0) t->exe[0] = 0;
            out = t;
        }
    }
    close(fd);
}

static const struct range *look(uint64_t pc) {
    pc -= base;
    size_t lo = 0, hi = ranges;
    while (lo < hi) {
        size_t mid = (lo + hi) / 2;
        if (map[mid].to <= pc) lo = mid + 1; else hi = mid;
    }
    return lo < ranges && map[lo].from <= pc ? &map[lo] : NULL;
}

static uint64_t top_of_stack(void) {
    if (!stack_top) {
        pthread_attr_t a;
        void *low;
        size_t size;
        stack_top = 1;
        if (!pthread_getattr_np(pthread_self(), &a)) {
            if (!pthread_attr_getstack(&a, &low, &size)) stack_top = (uint64_t)low + size;
            pthread_attr_destroy(&a);
        }
    }
    return stack_top;
}

/* rbp をたどり、いちばん近いリポジトリの関数を返す。たどれなければ NULL */
static const struct range *nearest(uint64_t *frame) {
    uint64_t top = top_of_stack();
    for (int i = 0; i < 4000; i++) {
        if ((uint64_t)frame + 16 > top || ((uint64_t)frame & 7)) return NULL;
        const struct range *r = look(frame[1] - 1);
        if (r) return r;
        uint64_t *up = (uint64_t *)frame[0];
        if (up <= frame) return NULL;
        frame = up;
    }
    return NULL;
}

void mcount(void) {
    if (!out || busy) return;
    if (!map) { atomic_fetch_add_explicit(&out->untabled, 1, memory_order_relaxed); return; }
    uint64_t *mine = __builtin_frame_address(0), *callee = (uint64_t *)mine[0];
    _Atomic uint64_t *known = &skip[(mine[1] ^ mine[1] >> 13) & 8191];
    if (atomic_load_explicit(known, memory_order_relaxed) == mine[1]) return;
    const struct range *to = look(mine[1] - 1);
    if (!to || !(to->flags & NAMED)) { atomic_store_explicit(known, mine[1], memory_order_relaxed); return; }
    busy = 1;
    const struct range *from = nearest(callee);
    if (!from) atomic_fetch_add_explicit(&out->orphans, 1, memory_order_relaxed);
    uint64_t key = (from ? (uint64_t)(from->index + 1) << 32 : 0) | (to->index + 1);
    uint32_t h = (uint32_t)((key * 0x9E3779B97F4A7C15ull) >> 47);
    for (unsigned i = 0;; i++) {
        struct call *c = &out->calls[(h + i) & (CALLS - 1)];
        uint64_t old = atomic_load_explicit(&c->key, memory_order_relaxed);
        if (old == 0 && atomic_compare_exchange_strong(&c->key, &old, key)) old = key;
        if (old == key) { atomic_fetch_add_explicit(&c->count, 1, memory_order_relaxed); break; }
        if (i == 4096) { atomic_fetch_add_explicit(&out->lost, 1, memory_order_relaxed); break; }
    }
    busy = 0;
}

/* 口(Unix ソケット)と、ふつうのファイルだけを数える。パイプや端末や TCP は数えない */
static void passed(int fd, int dir, const struct iovec *v, int n, ssize_t done) {
    if (!out || !map || busy || done <= 0) return;
    int keep = errno;
    busy = 1;
    struct stat st;
    char path[256] = "";
    int side = 0;
    if (!fstat(fd, &st)) {
        if (S_ISREG(st.st_mode)) {
            char link[32];
            snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
            ssize_t k = readlink(link, path, sizeof path - 1);
            path[k > 0 ? k : 0] = 0;
            if (!strstr(path, "/data/") && !strstr(path, "/state/")) path[0] = 0; /* 記録の置き場の中だけ */
        } else if (S_ISSOCK(st.st_mode)) {
            for (side = 1; side <= 2 && !path[0]; side++) {
                struct sockaddr_un a = {0};
                socklen_t len = sizeof a;
                if (!(side == 1 ? getsockname : getpeername)(fd, (struct sockaddr *)&a, &len) && a.sun_family == AF_UNIX && len > 2 && a.sun_path[0])
                    snprintf(path, sizeof path, "%s", a.sun_path);
            }
            side--;
        }
    }
    const struct range *who = path[0] ? nearest(__builtin_frame_address(0)) : NULL;
    if (who) {
        size_t len = strlen(path);
        const char *tail = len > 143 ? path + len - 143 : path;
        uint64_t lines = 0, left = done;
        if (dir)
            for (int i = 0; i < n && left; i++) {
                size_t m = v[i].iov_len < left ? v[i].iov_len : left;
                for (const char *p = v[i].iov_base, *e = p + m; (p = memchr(p, '\n', e - p)); p++) lines++;
                left -= m;
            }
        uint32_t h = who->index * 31 + dir;
        for (const char *p = tail; *p; p++) h = h * 33 + (unsigned char)*p;
        for (unsigned i = 0;; i++) {
            struct flow *f = &out->flows[(h + i) % FLOWS];
            uint32_t s = 0;
            if (atomic_compare_exchange_strong(&f->state, &s, 1)) {
                f->who = who->index, f->dir = dir, f->side = side;
                strcpy(f->path, tail);
                atomic_store(&f->state, 2);
                s = 2;
            }
            while (s == 1) s = atomic_load(&f->state);
            if (f->who == who->index && f->dir == (uint32_t)dir && f->side == (uint32_t)side && !strcmp(f->path, tail)) {
                atomic_fetch_add(&f->count, 1);
                atomic_fetch_add(&f->bytes, done);
                atomic_fetch_add(&f->lines, lines);
                uint64_t most = atomic_load(&f->most);
                while (most < (uint64_t)done && !atomic_compare_exchange_weak(&f->most, &most, done)) {}
                break;
            }
            if (i == FLOWS) { atomic_fetch_add(&out->lost, 1); break; }
        }
    }
    busy = 0;
    errno = keep;
}

#define ONE struct iovec one = {(void *)buf, len}
ssize_t write(int fd, const void *buf, size_t len) { ONE; ssize_t n = syscall(SYS_write, fd, buf, len); passed(fd, 1, &one, 1, n); return n; }
ssize_t send(int fd, const void *buf, size_t len, int flags) { ONE; ssize_t n = syscall(SYS_sendto, fd, buf, len, flags, NULL, 0); passed(fd, 1, &one, 1, n); return n; }
ssize_t writev(int fd, const struct iovec *v, int c) { ssize_t n = syscall(SYS_writev, fd, v, c); passed(fd, 1, v, c, n); return n; }
ssize_t sendmsg(int fd, const struct msghdr *m, int flags) { ssize_t n = syscall(SYS_sendmsg, fd, m, flags); passed(fd, 1, m->msg_iov, m->msg_iovlen, n); return n; }
ssize_t read(int fd, void *buf, size_t len) { ssize_t n = syscall(SYS_read, fd, buf, len); passed(fd, 0, NULL, 0, n); return n; }
ssize_t recv(int fd, void *buf, size_t len, int flags) { ssize_t n = syscall(SYS_recvfrom, fd, buf, len, flags, NULL, NULL); if (!(flags & MSG_PEEK)) passed(fd, 0, NULL, 0, n); return n; }
ssize_t readv(int fd, const struct iovec *v, int c) { ssize_t n = syscall(SYS_readv, fd, v, c); passed(fd, 0, NULL, 0, n); return n; }
ssize_t recvmsg(int fd, struct msghdr *m, int flags) { ssize_t n = syscall(SYS_recvmsg, fd, m, flags); if (!(flags & MSG_PEEK)) passed(fd, 0, NULL, 0, n); return n; }

/* rustc は、mcount を頼むと gcc に -pg も渡す。その gprof の仕掛け(時計の割り込みと、作業フォルダに書く gmon.out)は、試験の
 * 結果を変えてしまうので、何もしないものに差し替える */
void __monstartup(unsigned long from, unsigned long to) { (void)from, (void)to; }
void _mcleanup(void) {}
