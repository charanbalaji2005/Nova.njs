/* NovaJS runtime for the wasm32 target (JavaScript host: browsers, Node.js).
 *
 * Freestanding C (no libc). Implements the subset of the runtime ABI that
 * makes sense inside a browser sandbox. Host services are imported from
 * the "env" module and provided by the generated JavaScript glue:
 *   nova_host_write(ptr, len)          output (stdout / console)
 *   nova_host_panic(ptr, len)          throws a JavaScript Error
 *   nova_host_exit(code)               os.exit
 *   nova_host_fmt_f64(x, buf, f32)     number formatting (returns length)
 *   nova_host_parse_f64(ptr, len, ok)  number parsing
 *   nova_host_now_ms()                 performance.now()
 * plus libm functions (sin, cos, exp, log, pow, ...) mapped to Math.*.
 *
 * Memory: a bump allocator over linear memory (memory.grow). There is no
 * garbage collector on this target yet: memory is reclaimed when the
 * module instance is dropped. Features needing threads, files, sockets or
 * tensors are rejected at compile time; the stubs below only guard
 * against ABI drift.
 */
typedef long long i64;
typedef unsigned long long u64;
typedef int i32;
typedef unsigned int u32;
typedef unsigned char u8;
typedef unsigned long usize;
typedef _Bool bool;
#define NULL ((void *)0)

#define IMPORT(n) __attribute__((import_module("env"), import_name(#n)))
#define EXPORT(n) __attribute__((export_name(#n)))

IMPORT(nova_host_write) void host_write(const u8 *p, i32 n);
IMPORT(nova_host_panic) void host_panic(const u8 *p, i32 n);
IMPORT(nova_host_exit) void host_exit(i32 code);
IMPORT(nova_host_fmt_f64) i32 host_fmt_f64(double x, u8 *buf, i32 is_f32);
IMPORT(nova_host_parse_f64) double host_parse_f64(const u8 *p, i32 n, i32 *ok);
IMPORT(nova_host_now_ms) double host_now_ms(void);

/* ------------------------------------------------------------ libc bits */
void *memcpy(void *d, const void *s, usize n) {
    u8 *a = d; const u8 *b = s;
    while (n--) *a++ = *b++;
    return d;
}
void *memmove(void *d, const void *s, usize n) {
    u8 *a = d; const u8 *b = s;
    if (a < b) { while (n--) *a++ = *b++; }
    else { a += n; b += n; while (n--) *--a = *--b; }
    return d;
}
void *memset(void *d, int c, usize n) {
    u8 *a = d;
    while (n--) *a++ = (u8)c;
    return d;
}
int memcmp(const void *x, const void *y, usize n) {
    const u8 *a = x, *b = y;
    for (usize i = 0; i < n; i++) if (a[i] != b[i]) return a[i] < b[i] ? -1 : 1;
    return 0;
}

/* compiler-rt builtin used by LLVM for i64 overflow-checked multiply on
 * wasm32 (lowered through 128-bit multiplication). Implemented with 64-bit
 * parts so it does not recurse into itself. */
typedef struct { u64 lo, hi; } u128p;
static u128p mul64x64(u64 a, u64 b) {
    u64 a0 = (u32)a, a1 = a >> 32, b0 = (u32)b, b1 = b >> 32;
    u64 p00 = a0 * b0, p01 = a0 * b1, p10 = a1 * b0, p11 = a1 * b1;
    u64 mid = (p00 >> 32) + (u32)p01 + (u32)p10;
    u128p r;
    r.lo = (mid << 32) | (u32)p00;
    r.hi = p11 + (p01 >> 32) + (p10 >> 32) + (mid >> 32);
    return r;
}
__int128 __multi3(__int128 a, __int128 b) {
    u64 al = (u64)a, ah = (u64)((unsigned __int128)a >> 64), bl = (u64)b, bh = (u64)((unsigned __int128)b >> 64);
    u128p r = mul64x64(al, bl);
    r.hi += al * bh + ah * bl;
    return (__int128)(((unsigned __int128)r.hi << 64) | r.lo);
}

/* ------------------------------------------------------------ memory */
extern u8 __heap_base;
static usize heap_ptr = 0, heap_end = 0, heap_used = 0;

static void fatal(const char *msg);

static void *bump(i64 size) {
    if (size < 1) size = 1;
    usize n = ((usize)size + 15) & ~(usize)15;
    if (!heap_ptr) {
        heap_ptr = ((usize)&__heap_base + 15) & ~(usize)15;
        heap_end = __builtin_wasm_memory_size(0) * 65536;
    }
    if (heap_ptr + n > heap_end) {
        usize need = (heap_ptr + n - heap_end + 65535) / 65536;
        if (need < 16) need = 16;
        if (__builtin_wasm_memory_grow(0, need) == (usize)-1) fatal("out of memory (wasm linear memory cannot grow)");
        heap_end += need * 65536;
    }
    void *p = (void *)heap_ptr;
    heap_ptr += n;
    heap_used += n;
    return p; /* fresh linear memory is zero */
}

void *nova_alloc(i64 size) { return bump(size); }
void *nova_alloc_noscan(i64 size) { return bump(size); }
int nova_gc_flag = 0;
void nova_gc_safepoint(void) {}
void nova_gc_add_root(void *p, i64 n) { (void)p; (void)n; }
void nova_gc_collect(void) {}
i64 nova_gc_heap_bytes(void) { return (i64)heap_used; }
i64 nova_gc_live_bytes(void) { return (i64)heap_used; }
i64 nova_gc_collections(void) { return 0; }

/* ------------------------------------------------------------ strings */
typedef struct { i64 len; const u8 *data; } NStr;

static i64 slen(const NStr *s) { return s ? s->len : 0; }
static const u8 *sdata(const NStr *s) { return s ? s->data : (const u8 *)""; }

static NStr *new_bytes(const u8 *b, i64 n) {
    NStr *s = bump(16 + n);
    u8 *d = (u8 *)s + 16;
    memcpy(d, b, (usize)n);
    s->len = n;
    s->data = d;
    return s;
}
static i64 cstrlen(const char *c) { i64 n = 0; while (c[n]) n++; return n; }
static NStr *new_cstr(const char *c) { return new_bytes((const u8 *)c, cstrlen(c)); }

/* for JS bindings: allocate a string of `len` bytes for the host to fill */
EXPORT(nova_js_string) NStr *nova_js_string(i32 len) {
    NStr *s = bump(16 + len);
    s->len = len;
    s->data = (u8 *)s + 16;
    return s;
}
EXPORT(nova_js_string_data) const u8 *nova_js_string_data(NStr *s) { return sdata(s); }
EXPORT(nova_js_string_len) i32 nova_js_string_len(NStr *s) { return (i32)slen(s); }

static void fatal(const char *msg) { host_panic((const u8 *)msg, (i32)cstrlen(msg)); __builtin_unreachable(); }

void nova_panic(NStr *m) { host_panic(sdata(m), (i32)slen(m)); }
static void fatal2(const char *a, NStr *b) {
    NStr *p = new_cstr(a);
    NStr *parts[2] = {p, b};
    extern NStr *nova_str_concat_arr(NStr **, i64);
    nova_panic(nova_str_concat_arr(parts, 2));
}
void nova_assert_fail(NStr *m) { fatal2("assertion failed: ", m); }
extern NStr *nova_str_from_i64(i64);
void nova_bounds_fail(i64 i, i64 n) {
    NStr *parts[4] = {new_cstr("index out of range ["), nova_str_from_i64(i), new_cstr("] with length "), nova_str_from_i64(n)};
    extern NStr *nova_str_concat_arr(NStr **, i64);
    nova_panic(nova_str_concat_arr(parts, 4));
}
void nova_overflow_fail(void) { fatal("integer overflow"); }
void nova_divzero_fail(void) { fatal("integer divide by zero"); }
void nova_unwrap_fail(void) { fatal("unwrapped a nil optional value"); }

NStr *nova_str_concat(NStr *a, NStr *b) {
    i64 x = slen(a), y = slen(b);
    if (!x && b) return b;
    if (!y && a) return a;
    NStr *s = bump(16 + x + y);
    u8 *d = (u8 *)s + 16;
    memcpy(d, sdata(a), (usize)x);
    memcpy(d + x, sdata(b), (usize)y);
    s->len = x + y;
    s->data = d;
    return s;
}
NStr *nova_str_concat_arr(NStr **p, i64 n) {
    i64 t = 0;
    for (i64 i = 0; i < n; i++) t += slen(p[i]);
    NStr *s = bump(16 + t);
    u8 *d = (u8 *)s + 16;
    i64 o = 0;
    for (i64 i = 0; i < n; i++) { memcpy(d + o, sdata(p[i]), (usize)slen(p[i])); o += slen(p[i]); }
    s->len = t;
    s->data = d;
    return s;
}
bool nova_str_eq(NStr *a, NStr *b) { return slen(a) == slen(b) && memcmp(sdata(a), sdata(b), (usize)slen(a)) == 0; }
i32 nova_str_cmp(NStr *a, NStr *b) {
    i64 x = slen(a), y = slen(b), n = x < y ? x : y;
    int c = memcmp(sdata(a), sdata(b), (usize)n);
    if (c) return c;
    return x < y ? -1 : x > y;
}
i64 nova_str_len(NStr *s) { return slen(s); }
NStr *nova_str_from_u64(i64 v) {
    u8 buf[24]; int i = 24; u64 u = (u64)v;
    do { buf[--i] = '0' + u % 10; u /= 10; } while (u);
    return new_bytes(buf + i, 24 - i);
}
NStr *nova_str_from_i64(i64 v) {
    if (v >= 0) return nova_str_from_u64(v);
    u8 buf[24]; int i = 24; u64 u = (u64)(-(v + 1)) + 1;
    do { buf[--i] = '0' + u % 10; u /= 10; } while (u);
    buf[--i] = '-';
    return new_bytes(buf + i, 24 - i);
}
NStr *nova_str_from_f64(double x) { u8 b[64]; i32 n = host_fmt_f64(x, b, 0); return new_bytes(b, n); }
NStr *nova_str_from_f32(float x) { u8 b[64]; i32 n = host_fmt_f64((double)x, b, 1); return new_bytes(b, n); }

typedef struct { u8 *buf; i64 len, cap; } SB;
SB *nova_sb_new(void) { SB *s = bump(sizeof(SB)); s->cap = 64; s->buf = bump(64); return s; }
static void sb_bytes(SB *s, const u8 *b, i64 n) {
    if (s->len + n > s->cap) {
        i64 c = s->cap * 2; while (c < s->len + n) c *= 2;
        u8 *nb = bump(c); memcpy(nb, s->buf, (usize)s->len); s->buf = nb; s->cap = c;
    }
    memcpy(s->buf + s->len, b, (usize)n);
    s->len += n;
}
static void sb_c(SB *s, const char *c) { sb_bytes(s, (const u8 *)c, cstrlen(c)); }
void nova_sb_push(SB *s, NStr *x) { sb_bytes(s, sdata(x), slen(x)); }
NStr *nova_sb_finish(SB *s) { return new_bytes(s->buf, s->len); }

static NStr *quote(NStr *x, bool json) {
    SB *s = nova_sb_new();
    sb_c(s, "\"");
    const u8 *d = sdata(x);
    for (i64 i = 0; i < slen(x); i++) {
        u8 c = d[i];
        if (c == '"') sb_c(s, "\\\"");
        else if (c == '\\') sb_c(s, "\\\\");
        else if (c == '\n') sb_c(s, "\\n");
        else if (c == '\t') sb_c(s, "\\t");
        else if (c == '\r') sb_c(s, "\\r");
        else if (c < 0x20) {
            const char *hex = "0123456789abcdef";
            u8 e[8] = {'\\', 'u', '0', '0', (u8)hex[c >> 4], (u8)hex[c & 15]};
            if (json) sb_bytes(s, e, 6);
            else { u8 f[8] = {'\\', 'u', '{', (u8)hex[c >> 4], (u8)hex[c & 15], '}'}; sb_bytes(s, f, 6); }
        } else sb_bytes(s, &c, 1);
    }
    sb_c(s, "\"");
    return nova_sb_finish(s);
}
NStr *nova_str_quote(NStr *x) { return quote(x, 0); }
NStr *nova_json_quote(NStr *x) { return quote(x, 1); }
NStr *nova_json_f64(double x) {
    if (x != x || x - x != 0) return new_cstr("null");
    if (x == (double)(i64)x && x < 1e15 && x > -1e15) return nova_str_from_i64((i64)x);
    return nova_str_from_f64(x);
}

static i64 find(NStr *s, NStr *p) {
    i64 n = slen(s), m = slen(p);
    for (i64 i = 0; i + m <= n; i++) if (memcmp(sdata(s) + i, sdata(p), (usize)m) == 0) return i;
    return -1;
}
bool nova_str_contains(NStr *s, NStr *p) { return find(s, p) >= 0; }
bool nova_str_starts_with(NStr *s, NStr *p) { return slen(p) <= slen(s) && memcmp(sdata(s), sdata(p), (usize)slen(p)) == 0; }
bool nova_str_ends_with(NStr *s, NStr *p) { return slen(p) <= slen(s) && memcmp(sdata(s) + slen(s) - slen(p), sdata(p), (usize)slen(p)) == 0; }
i64 nova_str_index_of(NStr *s, NStr *p) { return find(s, p); }
static NStr *map_ascii(NStr *s, int up) {
    NStr *r = new_bytes(sdata(s), slen(s));
    u8 *d = (u8 *)r->data;
    for (i64 i = 0; i < r->len; i++) {
        if (up && d[i] >= 'a' && d[i] <= 'z') d[i] -= 32;
        if (!up && d[i] >= 'A' && d[i] <= 'Z') d[i] += 32;
    }
    return r;
}
NStr *nova_str_to_upper(NStr *s) { return map_ascii(s, 1); }
NStr *nova_str_to_lower(NStr *s) { return map_ascii(s, 0); }
NStr *nova_str_trim(NStr *s) {
    i64 a = 0, b = slen(s); const u8 *d = sdata(s);
    while (a < b && (d[a] == ' ' || d[a] == '\t' || d[a] == '\n' || d[a] == '\r')) a++;
    while (b > a && (d[b - 1] == ' ' || d[b - 1] == '\t' || d[b - 1] == '\n' || d[b - 1] == '\r')) b--;
    return new_bytes(d + a, b - a);
}

typedef struct { i64 len, cap; u8 *data; i64 esz, noscan; } NArr;
NArr *nova_array_new(i64 esz, i64 len, i32 noscan) {
    NArr *a = bump(sizeof(NArr));
    a->len = a->cap = len;
    a->esz = esz;
    a->noscan = noscan;
    a->data = len ? bump(esz * len) : NULL;
    return a;
}
void *nova_array_push_slot(NArr *a) {
    if (!a) fatal("push on a nil array");
    if (a->len == a->cap) {
        i64 nc = a->cap ? a->cap * 2 : 4;
        u8 *nd = bump(nc * a->esz);
        if (a->len) memcpy(nd, a->data, (usize)(a->len * a->esz));
        a->data = nd;
        a->cap = nc;
    }
    u8 *slot = a->data + a->len * a->esz;
    memset(slot, 0, (usize)a->esz);
    a->len++;
    return slot;
}
void *nova_array_pop_slot(NArr *a) {
    if (!a || !a->len) fatal("pop from an empty array");
    a->len--;
    return a->data + a->len * a->esz;
}
NArr *nova_array_slice(NArr *a, i64 lo, i64 hi) {
    i64 n = a ? a->len : 0, esz = a ? a->esz : 8;
    if (hi < 0) hi = n;
    if (lo < 0 || lo > hi || hi > n) fatal("slice bounds out of range");
    NArr *o = nova_array_new(esz, hi - lo, a ? (i32)a->noscan : 1);
    if (hi > lo) memcpy(o->data, a->data + lo * esz, (usize)((hi - lo) * esz));
    return o;
}
static NArr *str_array(NStr **items, i64 n) {
    NArr *a = nova_array_new(sizeof(NStr *), n, 0);
    memcpy(a->data, items, (usize)(n * sizeof(NStr *)));
    return a;
}
static i64 utf8_len(u8 c) { return c < 0x80 ? 1 : c < 0xE0 ? 2 : c < 0xF0 ? 3 : 4; }
NArr *nova_str_chars(NStr *s) {
    i64 n = slen(s); const u8 *d = sdata(s);
    NArr *a = nova_array_new(sizeof(NStr *), 0, 0);
    for (i64 i = 0; i < n;) {
        i64 l = utf8_len(d[i]); if (i + l > n) l = n - i;
        *(NStr **)nova_array_push_slot(a) = new_bytes(d + i, l);
        i += l;
    }
    return a;
}
NArr *nova_str_split(NStr *s, NStr *sep) {
    if (!slen(sep)) return nova_str_chars(s);
    NArr *a = nova_array_new(sizeof(NStr *), 0, 0);
    i64 n = slen(s), m = slen(sep), start = 0; const u8 *d = sdata(s);
    for (i64 i = 0; i + m <= n;) {
        if (memcmp(d + i, sdata(sep), (usize)m) == 0) {
            *(NStr **)nova_array_push_slot(a) = new_bytes(d + start, i - start);
            i += m; start = i;
        } else i++;
    }
    *(NStr **)nova_array_push_slot(a) = new_bytes(d + start, n - start);
    return a;
}
NStr *nova_str_replace(NStr *s, NStr *from, NStr *to) {
    if (!slen(from)) return s;
    SB *b = nova_sb_new();
    i64 n = slen(s), m = slen(from); const u8 *d = sdata(s);
    for (i64 i = 0; i < n;) {
        if (i + m <= n && memcmp(d + i, sdata(from), (usize)m) == 0) { nova_sb_push(b, to); i += m; }
        else { sb_bytes(b, d + i, 1); i++; }
    }
    return nova_sb_finish(b);
}
NStr *nova_str_substring(NStr *s, i64 lo, i64 hi) {
    i64 n = slen(s); const u8 *d = sdata(s);
    if (hi < 0 || hi > n) hi = n;
    if (lo < 0) lo = 0;
    if (lo > hi) lo = hi;
    while (lo < n && (d[lo] & 0xC0) == 0x80) lo++;
    while (hi < n && (d[hi] & 0xC0) == 0x80) hi++;
    return new_bytes(d + lo, hi > lo ? hi - lo : 0);
}
NStr *nova_str_char_at(NStr *s, i64 idx) {
    i64 n = slen(s), c = 0; const u8 *d = sdata(s);
    for (i64 i = 0; i < n;) {
        i64 l = utf8_len(d[i]);
        if (c == idx) return new_bytes(d + i, l);
        i += l; c++;
    }
    return new_cstr("");
}
NStr *nova_str_repeat(NStr *s, i64 k) {
    if (k < 0) fatal("negative repeat count");
    SB *b = nova_sb_new();
    for (i64 i = 0; i < k; i++) nova_sb_push(b, s);
    return nova_sb_finish(b);
}
u8 nova_str_byte_at(NStr *s, i64 i) {
    if (i < 0 || i >= slen(s)) nova_bounds_fail(i, slen(s));
    return sdata(s)[i];
}
NStr *nova_error_new(NStr *m) { return m ? m : new_cstr(""); }
NStr *nova_error_message(NStr *e) { return e ? e : new_cstr(""); }
NStr *nova_error_tostr(NStr *e) { return e ? e : new_cstr("nil"); }
NStr *nova_error_json(NStr *e) { return e ? nova_json_quote(e) : new_cstr("null"); }
i64 nova_parse_int(NStr *s, NStr **err) {
    NStr *t = nova_str_trim(s);
    i64 n = slen(t), i = 0, neg = 0; u64 v = 0; const u8 *d = sdata(t);
    if (n && (d[0] == '-' || d[0] == '+')) { neg = d[0] == '-'; i = 1; }
    if (i == n) goto bad;
    for (; i < n; i++) {
        if (d[i] < '0' || d[i] > '9') goto bad;
        u64 nv = v * 10 + (d[i] - '0');
        if (nv / 10 != v || nv > (u64)9223372036854775807LL + neg) goto bad;
        v = nv;
    }
    return neg ? (i64)(0 - v) : (i64)v;
bad:
    *err = nova_str_concat(new_cstr("invalid integer: "), nova_str_quote(t));
    return 0;
}
double nova_parse_float(NStr *s, NStr **err) {
    NStr *t = nova_str_trim(s);
    i32 ok = 0;
    double v = host_parse_f64(sdata(t), (i32)slen(t), &ok);
    if (!ok) { *err = nova_str_concat(new_cstr("invalid number: "), nova_str_quote(t)); return 0; }
    return v;
}

/* ------------------------------------------------------------ output */
void nova_println_arr(NStr **p, i64 n) {
    SB *s = nova_sb_new();
    for (i64 i = 0; i < n; i++) { if (i) sb_c(s, " "); nova_sb_push(s, p[i]); }
    sb_c(s, "\n");
    host_write(s->buf, (i32)s->len);
}

/* ------------------------------------------------------------ arrays */
static int cmp_kind(const u8 *a, const u8 *b, i32 k) {
#define C(T) { T x = *(const T *)a, y = *(const T *)b; return (x > y) - (x < y); }
    switch (k) {
    case 0: C(signed char) case 1: C(short) case 2: C(int) case 3: C(i64)
    case 4: C(u8) case 5: C(unsigned short) case 6: C(u32) case 7: C(u64)
    case 8: C(float) case 9: C(double)
    default: return nova_str_cmp(*(NStr **)a, *(NStr **)b);
    }
#undef C
}
static void swap_bytes(u8 *a, u8 *b, i64 n) { for (i64 i = 0; i < n; i++) { u8 t = a[i]; a[i] = b[i]; b[i] = t; } }
static void qsort_k(u8 *d, i64 n, i64 esz, i32 k) {
    while (n > 16) {
        i64 m = n / 2, i = 0, j = n - 1;
        swap_bytes(d + m * esz, d + (n - 1) * esz, esz);
        u8 *pv = d + (n - 1) * esz;
        for (i = 0, j = 0; j < n - 1; j++)
            if (cmp_kind(d + j * esz, pv, k) < 0) { swap_bytes(d + i * esz, d + j * esz, esz); i++; }
        swap_bytes(d + i * esz, pv, esz);
        if (i < n - i - 1) { qsort_k(d, i, esz, k); d += (i + 1) * esz; n -= i + 1; }
        else { qsort_k(d + (i + 1) * esz, n - i - 1, esz, k); n = i; }
    }
    for (i64 a = 1; a < n; a++)
        for (i64 b = a; b > 0 && cmp_kind(d + (b - 1) * esz, d + b * esz, k) > 0; b--) swap_bytes(d + (b - 1) * esz, d + b * esz, esz);
}
void nova_array_sort(NArr *a, i32 kind) { if (a && a->len > 1) qsort_k(a->data, a->len, a->esz, kind); }
void nova_array_reverse(NArr *a) {
    if (!a) return;
    for (i64 i = 0; i < a->len / 2; i++) swap_bytes(a->data + i * a->esz, a->data + (a->len - 1 - i) * a->esz, a->esz);
}
NStr *nova_array_join(NArr *a, NStr *sep) {
    SB *s = nova_sb_new();
    for (i64 i = 0; a && i < a->len; i++) { if (i) nova_sb_push(s, sep); nova_sb_push(s, ((NStr **)a->data)[i]); }
    return nova_sb_finish(s);
}
typedef struct { void *fn; void *env; } Closure;
NArr *nova_par_map(NArr *a, Closure *c, i32 ik, i32 ok, i32 mode) {
    (void)mode; /* no threads on this target: sequential */
    i64 n = a ? a->len : 0;
    NArr *o = nova_array_new(8, n, 1);
    for (i64 i = 0; i < n; i++) {
        u64 x = ((u64 *)a->data)[i], r;
        if (ik == 0 && ok == 0) r = (u64)((i64(*)(void *, i64))c->fn)(c->env, (i64)x);
        else if (ik == 0) { double y = ((double (*)(void *, i64))c->fn)(c->env, (i64)x); memcpy(&r, &y, 8); }
        else { double xd; memcpy(&xd, &x, 8);
            if (ok == 0) r = (u64)((i64(*)(void *, double))c->fn)(c->env, xd);
            else { double y = ((double (*)(void *, double))c->fn)(c->env, xd); memcpy(&r, &y, 8); } }
        ((u64 *)o->data)[i] = r;
    }
    return o;
}

/* ------------------------------------------------------------ maps (insertion ordered) */
typedef struct {
    i32 str_keys;
    i64 vsize, len, cap, slots; /* entries; index table size */
    i64 *ikeys; NStr **skeys; u8 **vals; i32 *index;
} NMap;
static u64 hash_bytes(const u8 *d, i64 n) { u64 h = 1469598103934665603ULL; for (i64 i = 0; i < n; i++) { h ^= d[i]; h *= 1099511628211ULL; } return h; }
static u64 hash_i(i64 k) { u64 x = (u64)k * 0x9E3779B97F4A7C15ULL; return x ^ (x >> 29); }
static u64 map_hash(NMap *m, i64 e) { return m->str_keys ? hash_bytes(sdata(m->skeys[e]), slen(m->skeys[e])) : hash_i(m->ikeys[e]); }
static void map_reindex(NMap *m, i64 slots) {
    m->slots = slots;
    m->index = bump(slots * sizeof(i32));
    for (i64 i = 0; i < slots; i++) m->index[i] = -1;
    for (i64 e = 0; e < m->len; e++) {
        u64 h = map_hash(m, e) & (u64)(slots - 1);
        while (m->index[h] >= 0) h = (h + 1) & (u64)(slots - 1);
        m->index[h] = (i32)e;
    }
}
NMap *nova_map_new(i32 kk, i64 vsize) { NMap *m = bump(sizeof(NMap)); m->str_keys = kk == 1; m->vsize = vsize; map_reindex(m, 16); return m; }
static i64 map_find(NMap *m, i64 ik, NStr *sk) {
    if (!m) fatal("use of a nil map");
    u64 h = (m->str_keys ? hash_bytes(sdata(sk), slen(sk)) : hash_i(ik)) & (u64)(m->slots - 1);
    for (;;) {
        i32 e = m->index[h];
        if (e < 0) return -1;
        if (m->str_keys ? nova_str_eq(m->skeys[e], sk) : m->ikeys[e] == ik) return e;
        h = (h + 1) & (u64)(m->slots - 1);
    }
}
static u8 *map_insert(NMap *m, i64 ik, NStr *sk) {
    i64 e = map_find(m, ik, sk);
    if (e >= 0) return m->vals[e];
    if (m->len == m->cap) {
        i64 nc = m->cap ? m->cap * 2 : 8;
        i64 *nik = bump(nc * 8); NStr **nsk = bump(nc * sizeof(NStr *)); u8 **nv = bump(nc * sizeof(u8 *));
        if (m->len) { memcpy(nik, m->ikeys, (usize)(m->len * 8)); memcpy(nsk, m->skeys, m->len * sizeof(NStr *)); memcpy(nv, m->vals, m->len * sizeof(u8 *)); }
        m->ikeys = nik; m->skeys = nsk; m->vals = nv; m->cap = nc;
    }
    e = m->len++;
    m->ikeys[e] = ik; m->skeys[e] = sk ? sk : new_cstr(""); m->vals[e] = bump(m->vsize);
    if (m->len * 2 > m->slots) map_reindex(m, m->slots * 2);
    else { u64 h = map_hash(m, e) & (u64)(m->slots - 1); while (m->index[h] >= 0) h = (h + 1) & (u64)(m->slots - 1); m->index[h] = (i32)e; }
    return m->vals[e];
}
void *nova_map_slot_i(NMap *m, i64 k) { return map_insert(m, k, NULL); }
void *nova_map_slot_s(NMap *m, NStr *k) { return map_insert(m, 0, k); }
void *nova_map_get_i(NMap *m, i64 k) { i64 e = map_find(m, k, NULL); return e < 0 ? NULL : m->vals[e]; }
void *nova_map_get_s(NMap *m, NStr *k) { i64 e = map_find(m, 0, k); return e < 0 ? NULL : m->vals[e]; }
bool nova_map_has_i(NMap *m, i64 k) { return map_find(m, k, NULL) >= 0; }
bool nova_map_has_s(NMap *m, NStr *k) { return map_find(m, 0, k) >= 0; }
static void map_delete(NMap *m, i64 e) {
    if (e < 0) return;
    i64 last = m->len - 1;
    m->ikeys[e] = m->ikeys[last]; m->skeys[e] = m->skeys[last]; m->vals[e] = m->vals[last];
    m->len--;
    map_reindex(m, m->slots);
}
void nova_map_delete_i(NMap *m, i64 k) { map_delete(m, map_find(m, k, NULL)); }
void nova_map_delete_s(NMap *m, NStr *k) { map_delete(m, map_find(m, 0, k)); }
i64 nova_map_len(NMap *m) { return m ? m->len : 0; }
NArr *nova_map_keys(NMap *m, i64 ksize) {
    if (m->str_keys) return str_array(m->skeys, m->len);
    NArr *a = nova_array_new(ksize, m->len, 1);
    for (i64 i = 0; i < m->len; i++) memcpy(a->data + i * ksize, &m->ikeys[i], (usize)ksize);
    return a;
}
NArr *nova_map_values(NMap *m) {
    NArr *a = nova_array_new(m->vsize, m->len, 0);
    for (i64 i = 0; i < m->len; i++) memcpy(a->data + i * m->vsize, m->vals[i], (usize)m->vsize);
    return a;
}
i64 nova_map_key_at_i(NMap *m, i64 i) { return m->ikeys[i]; }
NStr *nova_map_key_at_s(NMap *m, i64 i) { return m->skeys[i]; }
void *nova_map_val_at(NMap *m, i64 i) { return m->vals[i]; }

/* ------------------------------------------------------------ defer, time, random, os, accel */
static Closure *defers[4096];
static i64 ndefers = 0;
i64 nova_defer_depth(void) { return ndefers; }
void nova_defer_push(Closure *c) { if (ndefers == 4096) fatal("too many pending defers"); defers[ndefers++] = c; }
void nova_defer_run(i64 d) { while (ndefers > d) { Closure *c = defers[--ndefers]; ((void (*)(void *))c->fn)(c->env); } }
i64 nova_time_now(void) { return (i64)(host_now_ms() * 1e6); }
static u64 rng[4] = {0x9E3779B97F4A7C15ULL, 0xBF58476D1CE4E5B9ULL, 0x94D049BB133111EBULL, 12345};
static u64 rotl(u64 x, int k) { return (x << k) | (x >> (64 - k)); }
static u64 next_u64(void) {
    u64 r = rotl(rng[1] * 5, 7) * 9, t = rng[1] << 17;
    rng[2] ^= rng[0]; rng[3] ^= rng[1]; rng[1] ^= rng[2]; rng[0] ^= rng[3]; rng[2] ^= t; rng[3] = rotl(rng[3], 45);
    return r;
}
void nova_random_seed(i64 s) {
    u64 x = (u64)s;
    for (int i = 0; i < 4; i++) { x += 0x9E3779B97F4A7C15ULL; u64 z = x; z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL; z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL; rng[i] = z ^ (z >> 31); }
}
double nova_random_f64(void) { return (double)(next_u64() >> 11) * (1.0 / 9007199254740992.0); }
i64 nova_random_int(i64 lo, i64 hi) { if (hi <= lo) fatal("random.int: empty range"); return lo + (i64)(next_u64() % (u64)(hi - lo)); }
NArr *nova_os_args(void) { return nova_array_new(sizeof(NStr *), 0, 0); }
NStr *nova_os_env(NStr *n) { (void)n; return new_cstr(""); }
void nova_os_exit(i64 c) { host_exit((i32)c); __builtin_unreachable(); }
void nova_accel_push(i32 m) { (void)m; }
void nova_accel_pop(void) {}
NStr *nova_accel_info(void) { return new_cstr("wasm32: single-threaded; accelerate runs sequentially (no SIMD/thread planner on this target)"); }
bool nova_gpu_available(void) { return 0; }
NStr *nova_gc_stats(void) { return new_cstr("gc: not available on wasm32 (bump allocation; memory is released with the module instance)"); }

void nova_rt_init(i32 argc, void *argv) { (void)argc; (void)argv; }
void nova_rt_shutdown(void) {}

void nova_wasm_unsupported(const char *w) { fatal(w); }
