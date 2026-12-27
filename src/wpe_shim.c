#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef void *EGLDisplay;
typedef void *EGLConfig;
typedef void *EGLSurface;
typedef void *EGLContext;
typedef int32_t EGLint;
typedef unsigned int EGLBoolean;
typedef unsigned int GLenum;
typedef int GLint;
typedef int GLsizei;

#define EGL_TRUE_VAL 1
#define EGL_NONE_VAL 0x3038
#define EGL_SAMPLES_VAL 0x3031
#define EGL_SAMPLE_BUFFERS_VAL 0x3032

#define GL_TEXTURE_2D_VAL 0x0DE1
#define GL_TEXTURE_BINDING_2D_VAL 0x8069
#define GL_BGRA_EXT_VAL 0x80E1
#define GL_UNSIGNED_BYTE_VAL 0x1401

#define MAX_SURFACES 8

typedef struct {
    EGLSurface surf;
    int dirty;
} SurfaceSlot;

static int g_is_child = 0;
static int g_profile_applied = 0;
static int g_target_fps = 0;
static int g_no_msaa = 0;
static int g_web_opt = 0;
static const char *g_cef_profile = NULL;
static pthread_t g_main_tid;

static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;
static SurfaceSlot g_surfaces[MAX_SURFACES];
static EGLSurface g_cur_surface = NULL;
static GLint g_web_tex_id = 0;
static GLsizei g_web_tex_w = 0;
static GLsizei g_web_tex_h = 0;
static int g_frame_cb_ran = 0;

static int is_cef_child_process(void) {
    int fd = open("/proc/self/cmdline", O_RDONLY);
    if (fd < 0) {
        return 0;
    }
    char buf[8192];
    ssize_t n = read(fd, buf, sizeof(buf) - 1);
    close(fd);
    if (n <= 0) {
        return 0;
    }
    buf[n] = '\0';
    ssize_t i = 0;
    while (i < n) {
        const char *arg = buf + i;
        if (strncmp(arg, "--type=", 7) == 0) {
            return 1;
        }
        i += (ssize_t)strlen(arg) + 1;
    }
    return 0;
}

__attribute__((constructor)) static void init_shim(void) {
    g_main_tid = pthread_self();
    if (is_cef_child_process()) {
        g_is_child = 1;
        return;
    }
    const char *prof = getenv("STRAWHAT_CEF_PROFILE");
    if (prof && prof[0] != '\0') {
        g_cef_profile = prof;
    }
    const char *fps_env = getenv("STRAWHAT_WPE_FPS");
    if (fps_env && fps_env[0] != '\0') {
        int v = atoi(fps_env);
        if (v > 0) {
            if (v > 60) {
                v = 60;
            }
            g_target_fps = v;
        }
    }
    const char *no_msaa = getenv("STRAWHAT_WPE_NO_MSAA");
    if (no_msaa && strcmp(no_msaa, "1") == 0) {
        g_no_msaa = 1;
    }
    const char *web_opt = getenv("STRAWHAT_WPE_WEB_OPTIMIZE");
    if (web_opt && strcmp(web_opt, "1") == 0) {
        g_web_opt = 1;
    }
}

static int is_hex_digit(char c) {
    return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
}

static int prefix_matches(const char *src, size_t prefix_len, const char *base) {
    if (!base || base[0] == '\0') {
        return 0;
    }
    size_t blen = strlen(base);
    while (blen > 1 && base[blen - 1] == '/') {
        blen--;
    }
    while (prefix_len > 1 && src[prefix_len - 1] == '/') {
        prefix_len--;
    }
    return prefix_len == blen && memcmp(src, base, blen) == 0;
}

static int is_temp_uuid_v4_path(const char *src, size_t len) {
    if (!src || len <= 37 || src[0] != '/' || src[len - 37] != '/') {
        return 0;
    }
    const char *u = src + len - 36;
    for (size_t i = 0; i < 36; i++) {
        if (i == 8 || i == 13 || i == 18 || i == 23) {
            if (u[i] != '-') {
                return 0;
            }
        } else if (i == 14) {
            if (u[i] != '4') {
                return 0;
            }
        } else if (i == 19) {
            char c = u[i];
            if (!(c == '8' || c == '9' || c == 'a' || c == 'b' || c == 'A' || c == 'B')) {
                return 0;
            }
        } else if (!is_hex_digit(u[i])) {
            return 0;
        }
    }
    size_t prefix_len = len - 37;
    if (prefix_matches(src, prefix_len, "/tmp")) {
        return 1;
    }
    const char *tmpdir = getenv("TMPDIR");
    return prefix_matches(src, prefix_len, tmpdir);
}

static SurfaceSlot *find_or_add_surface_locked(EGLSurface surf, int init_dirty) {
    if (!surf) {
        return NULL;
    }
    for (int i = 0; i < MAX_SURFACES; i++) {
        if (g_surfaces[i].surf == surf) {
            return &g_surfaces[i];
        }
    }
    for (int i = 0; i < MAX_SURFACES; i++) {
        if (g_surfaces[i].surf == NULL) {
            g_surfaces[i].surf = surf;
            g_surfaces[i].dirty = init_dirty;
            return &g_surfaces[i];
        }
    }
    return NULL;
}

static void mark_all_surfaces_dirty_locked(int min_dirty) {
    for (int i = 0; i < MAX_SURFACES; i++) {
        if (g_surfaces[i].surf != NULL && g_surfaces[i].dirty < min_dirty) {
            g_surfaces[i].dirty = min_dirty;
        }
    }
}

int cef_string_utf8_to_utf16(const char *src, size_t src_len, void *output) {
    typedef int (*fn_t)(const char *, size_t, void *);
    static fn_t real_fn = NULL;
    if (!real_fn) {
        real_fn = (fn_t)dlsym(RTLD_NEXT, "cef_string_utf8_to_utf16");
    }
    if (!real_fn) {
        return 0;
    }
    if (!g_is_child && g_cef_profile && !g_profile_applied && src &&
        is_temp_uuid_v4_path(src, src_len)) {
        g_profile_applied = 1;
        return real_fn(g_cef_profile, strlen(g_cef_profile), output);
    }
    return real_fn(src, src_len, output);
}

void *cef_browser_host_create_browser_sync(void *window_info, void *client, const void *url,
                                           const void *settings, void *extra_info,
                                           void *request_context) {
    typedef void *(*fn_t)(void *, void *, const void *, const void *, void *, void *);
    static fn_t real_fn = NULL;
    if (!real_fn) {
        real_fn = (fn_t)dlsym(RTLD_NEXT, "cef_browser_host_create_browser_sync");
    }
    if (!real_fn) {
        return NULL;
    }
    if (!g_is_child && g_target_fps > 0 && settings != NULL) {
        size_t sz = *(const size_t *)settings;
        if (sz >= sizeof(size_t) + sizeof(int) && sz <= 4096) {
            uint8_t buf[4096];
            memcpy(buf, settings, sz);
            int fps_val = g_target_fps;
            memcpy(buf + sizeof(size_t), &fps_val, sizeof(int));
            return real_fn(window_info, client, url, buf, extra_info, request_context);
        }
    }
    return real_fn(window_info, client, url, settings, extra_info, request_context);
}

EGLBoolean eglChooseConfig(EGLDisplay dpy, const EGLint *attrib_list, EGLConfig *configs,
                           EGLint config_size, EGLint *num_config) {
    typedef EGLBoolean (*fn_t)(EGLDisplay, const EGLint *, EGLConfig *, EGLint, EGLint *);
    static fn_t real_fn = NULL;
    if (!real_fn) {
        real_fn = (fn_t)dlsym(RTLD_NEXT, "eglChooseConfig");
    }
    if (!real_fn) {
        return 0;
    }
    if (!g_is_child && g_no_msaa && attrib_list != NULL) {
        EGLint copy[130];
        size_t n = 0;
        for (size_t i = 0; i < 64; i++) {
            EGLint k = attrib_list[i * 2];
            copy[n++] = k;
            if (k == EGL_NONE_VAL) {
                return real_fn(dpy, copy, configs, config_size, num_config);
            }
            EGLint v = attrib_list[i * 2 + 1];
            if (k == EGL_SAMPLES_VAL || k == EGL_SAMPLE_BUFFERS_VAL) {
                v = 0;
            }
            copy[n++] = v;
        }
    }
    return real_fn(dpy, attrib_list, configs, config_size, num_config);
}

EGLBoolean eglMakeCurrent(EGLDisplay dpy, EGLSurface draw, EGLSurface read, EGLContext ctx) {
    typedef EGLBoolean (*fn_t)(EGLDisplay, EGLSurface, EGLSurface, EGLContext);
    static fn_t real_fn = NULL;
    if (!real_fn) {
        real_fn = (fn_t)dlsym(RTLD_NEXT, "eglMakeCurrent");
    }
    if (!real_fn) {
        return 0;
    }
    EGLBoolean ret = real_fn(dpy, draw, read, ctx);
    if (!g_is_child && g_web_opt && ret) {
        pthread_mutex_lock(&g_lock);
        g_cur_surface = draw;
        if (draw != NULL) {
            (void)find_or_add_surface_locked(draw, 4);
        }
        pthread_mutex_unlock(&g_lock);
    }
    return ret;
}

void glTexImage2D(GLenum target, GLint level, GLint internalformat, GLsizei width, GLsizei height,
                  GLint border, GLenum format, GLenum type, const void *data) {
    typedef void (*tex_fn_t)(GLenum, GLint, GLint, GLsizei, GLsizei, GLint, GLenum, GLenum,
                             const void *);
    typedef void (*sub_fn_t)(GLenum, GLint, GLint, GLint, GLsizei, GLsizei, GLenum, GLenum,
                             const void *);
    typedef void (*get_fn_t)(GLenum, GLint *);
    static tex_fn_t real_tex = NULL;
    static sub_fn_t real_sub = NULL;
    static get_fn_t real_get = NULL;
    if (!real_tex) {
        real_tex = (tex_fn_t)dlsym(RTLD_NEXT, "glTexImage2D");
    }
    if (!real_sub) {
        real_sub = (sub_fn_t)dlsym(RTLD_NEXT, "glTexSubImage2D");
    }
    if (!real_get) {
        real_get = (get_fn_t)dlsym(RTLD_NEXT, "glGetIntegerv");
    }
    if (!real_tex) {
        return;
    }
    if (!g_is_child && g_web_opt && target == GL_TEXTURE_2D_VAL && level == 0) {
        if (data == NULL) {
            pthread_mutex_lock(&g_lock);
            g_web_tex_id = 0;
            g_web_tex_w = 0;
            g_web_tex_h = 0;
            mark_all_surfaces_dirty_locked(2);
            pthread_mutex_unlock(&g_lock);
            real_tex(target, level, internalformat, width, height, border, format, type, data);
            return;
        }
        if (format == GL_BGRA_EXT_VAL && type == GL_UNSIGNED_BYTE_VAL) {
            GLint tex = 0;
            if (real_get) {
                real_get(GL_TEXTURE_BINDING_2D_VAL, &tex);
            }
            pthread_mutex_lock(&g_lock);
            mark_all_surfaces_dirty_locked(1);
            int can_sub = (tex > 0 && tex == g_web_tex_id && width == g_web_tex_w &&
                           height == g_web_tex_h && real_sub != NULL);
            pthread_mutex_unlock(&g_lock);
            if (can_sub) {
                real_sub(target, 0, 0, 0, width, height, format, type, data);
                return;
            }
            real_tex(target, level, internalformat, width, height, border, format, type, data);
            if (tex > 0) {
                pthread_mutex_lock(&g_lock);
                g_web_tex_id = tex;
                g_web_tex_w = width;
                g_web_tex_h = height;
                pthread_mutex_unlock(&g_lock);
            }
            return;
        }
    }
    real_tex(target, level, internalformat, width, height, border, format, type, data);
}

void glDrawArrays(GLenum mode, GLint first, GLsizei count) {
    typedef void (*fn_t)(GLenum, GLint, GLsizei);
    static fn_t real_fn = NULL;
    if (!real_fn) {
        real_fn = (fn_t)dlsym(RTLD_NEXT, "glDrawArrays");
    }
    if (!real_fn) {
        return;
    }
    if (!g_is_child && g_web_opt) {
        pthread_mutex_lock(&g_lock);
        EGLSurface cur = g_cur_surface;
        int skip = 0;
        if (cur != NULL) {
            for (int i = 0; i < MAX_SURFACES; i++) {
                if (g_surfaces[i].surf == cur) {
                    if (g_surfaces[i].dirty <= 0) {
                        skip = 1;
                    }
                    break;
                }
            }
        }
        pthread_mutex_unlock(&g_lock);
        if (skip) {
            return;
        }
    }
    real_fn(mode, first, count);
}

EGLBoolean eglSwapBuffers(EGLDisplay dpy, EGLSurface surface) {
    typedef EGLBoolean (*fn_t)(EGLDisplay, EGLSurface);
    static fn_t real_fn = NULL;
    if (!real_fn) {
        real_fn = (fn_t)dlsym(RTLD_NEXT, "eglSwapBuffers");
    }
    if (!real_fn) {
        return 0;
    }
    if (!g_is_child && g_web_opt) {
        pthread_mutex_lock(&g_lock);
        g_frame_cb_ran = 1;
        SurfaceSlot *slot = find_or_add_surface_locked(surface, 3);
        if (slot && slot->dirty <= 0) {
            pthread_mutex_unlock(&g_lock);
            return EGL_TRUE_VAL;
        }
        if (slot && slot->dirty > 0) {
            slot->dirty--;
        }
        pthread_mutex_unlock(&g_lock);
    }
    return real_fn(dpy, surface);
}

int usleep(useconds_t usec) {
    typedef int (*fn_t)(useconds_t);
    static fn_t real_fn = NULL;
    if (!real_fn) {
        real_fn = (fn_t)dlsym(RTLD_NEXT, "usleep");
    }
    if (!real_fn) {
        return 0;
    }
    if (!g_is_child && g_web_opt && pthread_equal(pthread_self(), g_main_tid) && usec <= 100000) {
        pthread_mutex_lock(&g_lock);
        if (g_frame_cb_ran == 0) {
            pthread_mutex_unlock(&g_lock);
            return 0;
        }
        g_frame_cb_ran = 0;
        pthread_mutex_unlock(&g_lock);
    }
    return real_fn(usec);
}
