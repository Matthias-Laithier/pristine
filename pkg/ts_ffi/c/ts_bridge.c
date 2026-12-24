#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <stdbool.h>

#include "tree_sitter/api.h"

extern const TSLanguage *tree_sitter_python(void);
extern const TSLanguage *tree_sitter_typescript(void);
extern const TSLanguage *tree_sitter_tsx(void);
extern const TSLanguage *tree_sitter_javascript(void);
extern const TSLanguage *tree_sitter_rust(void);

#define PTS_LANG_COUNT 5u
#define PTS_NONE_NODE  0xFFFFFFFFu

#define PTS_FLAG_NAMED     1u
#define PTS_FLAG_ERROR     2u
#define PTS_FLAG_HAS_ERROR 4u
#define PTS_FLAG_MISSING   8u
#define PTS_FLAG_EXTRA     16u

typedef struct {
    uint32_t words[16];
} PtsRawNode;

typedef struct {
    PtsRawNode *nodes;
    size_t len;
    size_t cap;
} PtsParseResult;

typedef struct {
    uint32_t node_idx;
    uint32_t last_child;
    uint32_t last_named_child;
} PtsWalkFrame;

static const TSLanguage *pts_language_for_id(uint32_t lang_id) {
    switch (lang_id) {
        case 0u: return tree_sitter_python();
        case 1u: return tree_sitter_typescript();
        case 2u: return tree_sitter_tsx();
        case 3u: return tree_sitter_javascript();
        case 4u: return tree_sitter_rust();
        default: return NULL;
    }
}

static _Thread_local TSParser *g_parsers[PTS_LANG_COUNT] = { NULL, NULL, NULL, NULL, NULL };

static TSParser *pts_get_parser(uint32_t lang_id) {
    if (lang_id >= PTS_LANG_COUNT) {
        return NULL;
    }
    TSParser *p = g_parsers[lang_id];
    if (p != NULL) {
        return p;
    }
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return NULL;
    }
    p = ts_parser_new();
    if (p == NULL) {
        return NULL;
    }
    if (!ts_parser_set_language(p, lang)) {
        ts_parser_delete(p);
        return NULL;
    }
    g_parsers[lang_id] = p;
    return p;
}

static bool pts_result_push(PtsParseResult *res, const PtsRawNode *node) {
    if (res->len == res->cap) {
        size_t new_cap = res->cap == 0 ? 64 : res->cap * 2;
        if (new_cap < res->cap) {
            return false;
        }
        PtsRawNode *new_nodes = (PtsRawNode *)realloc(res->nodes, new_cap * sizeof(PtsRawNode));
        if (new_nodes == NULL) {
            return false;
        }
        res->nodes = new_nodes;
        res->cap = new_cap;
    }
    res->nodes[res->len++] = *node;
    return true;
}

static bool pts_stack_push(PtsWalkFrame **stack, size_t *len, size_t *cap, PtsWalkFrame frame) {
    if (*len == *cap) {
        size_t new_cap = *cap == 0 ? 64 : *cap * 2;
        if (new_cap < *cap) {
            return false;
        }
        PtsWalkFrame *new_stack = (PtsWalkFrame *)realloc(*stack, new_cap * sizeof(PtsWalkFrame));
        if (new_stack == NULL) {
            return false;
        }
        *stack = new_stack;
        *cap = new_cap;
    }
    (*stack)[(*len)++] = frame;
    return true;
}

static uint32_t pts_node_flags(TSNode node) {
    uint32_t flags = 0u;
    if (ts_node_is_named(node))     flags |= PTS_FLAG_NAMED;
    if (ts_node_is_error(node))     flags |= PTS_FLAG_ERROR;
    if (ts_node_has_error(node))    flags |= PTS_FLAG_HAS_ERROR;
    if (ts_node_is_missing(node))   flags |= PTS_FLAG_MISSING;
    if (ts_node_is_extra(node))     flags |= PTS_FLAG_EXTRA;
    return flags;
}

static void pts_init_node(PtsRawNode *out, TSNode node, uint16_t field_id, uint32_t parent_idx) {
    uint16_t kind_id = (uint16_t)ts_node_symbol(node);
    TSPoint start_pt = ts_node_start_point(node);
    TSPoint end_pt = ts_node_end_point(node);

    out->words[0]  = (uint32_t)kind_id | ((uint32_t)field_id << 16);
    out->words[1]  = pts_node_flags(node);
    out->words[2]  = ts_node_start_byte(node);
    out->words[3]  = ts_node_end_byte(node);
    out->words[4]  = start_pt.row;
    out->words[5]  = start_pt.column;
    out->words[6]  = end_pt.row;
    out->words[7]  = end_pt.column;
    out->words[8]  = parent_idx;
    out->words[9]  = PTS_NONE_NODE;
    out->words[10] = PTS_NONE_NODE;
    out->words[11] = PTS_NONE_NODE;
    out->words[12] = PTS_NONE_NODE;
    out->words[13] = PTS_NONE_NODE;
    out->words[14] = 0u;
    out->words[15] = 0u;
}

uint64_t pts_parse(uint32_t lang_id, const uint8_t *src, size_t src_len) {
    if (src_len > UINT32_MAX) {
        return 0u;
    }
    TSParser *parser = pts_get_parser(lang_id);
    if (parser == NULL) {
        return 0u;
    }
    const char *input = (src != NULL) ? (const char *)src : "";
    TSTree *tree = ts_parser_parse_string(parser, NULL, input, (uint32_t)src_len);
    if (tree == NULL) {
        return 0u;
    }

    PtsParseResult *res = (PtsParseResult *)calloc(1, sizeof(PtsParseResult));
    if (res == NULL) {
        ts_tree_delete(tree);
        return 0u;
    }

    PtsWalkFrame *stack = NULL;
    size_t stack_len = 0;
    size_t stack_cap = 0;

    TSTreeCursor cursor = ts_tree_cursor_new(ts_tree_root_node(tree));
    bool ok = true;

    for (;;) {
        TSNode node = ts_tree_cursor_current_node(&cursor);
        uint16_t field_id = (stack_len > 0) ? (uint16_t)ts_tree_cursor_current_field_id(&cursor) : 0u;
        uint32_t parent_idx = (stack_len > 0) ? stack[stack_len - 1].node_idx : PTS_NONE_NODE;
        uint32_t idx = (uint32_t)res->len;

        PtsRawNode raw;
        pts_init_node(&raw, node, field_id, parent_idx);

        if (stack_len > 0) {
            PtsWalkFrame *parent = &stack[stack_len - 1];
            PtsRawNode *parent_node = &res->nodes[parent->node_idx];

            raw.words[11] = parent->last_child;
            if (parent->last_child == PTS_NONE_NODE) {
                parent_node->words[9] = idx;
            } else {
                res->nodes[parent->last_child].words[10] = idx;
            }
            parent->last_child = idx;
            parent_node->words[14] += 1u;

            if ((raw.words[1] & PTS_FLAG_NAMED) != 0u) {
                raw.words[13] = parent->last_named_child;
                if (parent->last_named_child != PTS_NONE_NODE) {
                    res->nodes[parent->last_named_child].words[12] = idx;
                }
                parent->last_named_child = idx;
                parent_node->words[15] += 1u;
            }
        }

        if (!pts_result_push(res, &raw)) {
            ok = false;
            break;
        }

        if (ts_tree_cursor_goto_first_child(&cursor)) {
            PtsWalkFrame frame = { idx, PTS_NONE_NODE, PTS_NONE_NODE };
            if (!pts_stack_push(&stack, &stack_len, &stack_cap, frame)) {
                ok = false;
                break;
            }
            continue;
        }

        if (ts_tree_cursor_goto_next_sibling(&cursor)) {
            continue;
        }

        bool found_next = false;
        while (stack_len > 0) {
            if (!ts_tree_cursor_goto_parent(&cursor)) {
                stack_len = 0;
                break;
            }
            stack_len -= 1;
            if (ts_tree_cursor_goto_next_sibling(&cursor)) {
                found_next = true;
                break;
            }
        }
        if (!found_next) {
            break;
        }
    }

    ts_tree_cursor_delete(&cursor);
    ts_tree_delete(tree);
    free(stack);

    if (!ok) {
        free(res->nodes);
        free(res);
        return 0u;
    }

    return (uint64_t)(uintptr_t)res;
}

uint64_t pts_result_node_count(uint64_t handle) {
    if (handle == 0u) {
        return 0u;
    }
    const PtsParseResult *res = (const PtsParseResult *)(uintptr_t)handle;
    return (uint64_t)res->len;
}

uint64_t pts_result_copy_nodes(uint64_t handle, uint8_t *dst, size_t dst_len) {
    if (handle == 0u || dst == NULL || dst_len == 0u) {
        return 0u;
    }
    const PtsParseResult *res = (const PtsParseResult *)(uintptr_t)handle;
    size_t max_nodes = dst_len / sizeof(PtsRawNode);
    size_t to_copy = (res->len < max_nodes) ? res->len : max_nodes;
    size_t byte_len = to_copy * sizeof(PtsRawNode);
    if (byte_len > 0u) {
        memcpy(dst, res->nodes, byte_len);
    }
    return (uint64_t)byte_len;
}

void pts_result_free(uint64_t handle) {
    if (handle == 0u) {
        return;
    }
    PtsParseResult *res = (PtsParseResult *)(uintptr_t)handle;
    free(res->nodes);
    free(res);
}

uint32_t pts_symbol_count(uint32_t lang_id) {
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return 0u;
    }
    return ts_language_symbol_count(lang);
}

static const uint32_t PTS_PACKED_SENTINEL = 0xFFFFFFFFu;
uint64_t pts_symbol_names_packed(uint32_t lang_id, uint8_t *dst, size_t dst_len);
uint64_t pts_field_names_packed(uint32_t lang_id, uint8_t *dst, size_t dst_len);

uint64_t pts_symbol_name(uint32_t lang_id, uint32_t sym_id, uint8_t *dst, size_t dst_len) {
    if (sym_id == PTS_PACKED_SENTINEL) {
        return pts_symbol_names_packed(lang_id, dst, dst_len);
    }
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return 0u;
    }
    const char *name = ts_language_symbol_name(lang, (TSSymbol)sym_id);
    if (name == NULL) {
        return 0u;
    }
    size_t len = strlen(name);
    if (dst != NULL && dst_len > 0u) {
        size_t copy_len = (len < dst_len) ? len : dst_len;
        memcpy(dst, name, copy_len);
    }
    return (uint64_t)len;
}

uint32_t pts_symbol_is_named(uint32_t lang_id, uint32_t sym_id) {
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return 0u;
    }
    TSSymbolType t = ts_language_symbol_type(lang, (TSSymbol)sym_id);
    return (t == TSSymbolTypeRegular) ? 1u : 0u;
}

uint32_t pts_field_count(uint32_t lang_id) {
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return 0u;
    }
    return ts_language_field_count(lang);
}

uint64_t pts_field_name(uint32_t lang_id, uint32_t field_id, uint8_t *dst, size_t dst_len) {
    if (field_id == PTS_PACKED_SENTINEL) {
        return pts_field_names_packed(lang_id, dst, dst_len);
    }
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return 0u;
    }
    const char *name = ts_language_field_name_for_id(lang, (TSFieldId)field_id);
    if (name == NULL) {
        return 0u;
    }
    size_t len = strlen(name);
    if (dst != NULL && dst_len > 0u) {
        size_t copy_len = (len < dst_len) ? len : dst_len;
        memcpy(dst, name, copy_len);
    }
    return (uint64_t)len;
}

uint32_t pts_id_for_kind(uint32_t lang_id, const uint8_t *name, size_t name_len, uint32_t named) {
    if (name_len > UINT32_MAX || (name == NULL && name_len > 0u)) {
        return 0xFFFFu;
    }
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return 0xFFFFu;
    }
    const char *ptr = (name != NULL) ? (const char *)name : "";
    TSSymbol sym = ts_language_symbol_for_name(lang, ptr, (uint32_t)name_len, named != 0u);
    if (sym == 0u) {
        return 0xFFFFu;
    }
    return (uint32_t)sym;
}

typedef struct {
    uint8_t *bytes;
    size_t len;
    uint32_t count;
} PtsPackedNames;

static _Thread_local PtsPackedNames g_sym_tables[PTS_LANG_COUNT];
static _Thread_local PtsPackedNames g_fld_tables[PTS_LANG_COUNT];

static const PtsPackedNames *pts_build_packed_symbols(uint32_t lang_id) {
    if (lang_id >= PTS_LANG_COUNT) {
        return NULL;
    }
    PtsPackedNames *cache = &g_sym_tables[lang_id];
    if (cache->bytes != NULL) {
        return cache;
    }
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return NULL;
    }
    uint32_t count = ts_language_symbol_count(lang);
    size_t total = 0u;
    for (uint32_t i = 0u; i < count; i++) {
        const char *name = ts_language_symbol_name(lang, (TSSymbol)i);
        total += (name != NULL ? strlen(name) : 0u) + 1u;
    }
    if (total == 0u) {
        return NULL;
    }
    uint8_t *buf = (uint8_t *)malloc(total);
    if (buf == NULL) {
        return NULL;
    }
    size_t pos = 0u;
    for (uint32_t i = 0u; i < count; i++) {
        const char *name = ts_language_symbol_name(lang, (TSSymbol)i);
        if (name != NULL) {
            size_t len = strlen(name);
            if (len > 0u) {
                memcpy(buf + pos, name, len);
                pos += len;
            }
        }
        buf[pos++] = 0u;
    }
    cache->bytes = buf;
    cache->len = total;
    cache->count = count;
    return cache;
}

static const PtsPackedNames *pts_build_packed_fields(uint32_t lang_id) {
    if (lang_id >= PTS_LANG_COUNT) {
        return NULL;
    }
    PtsPackedNames *cache = &g_fld_tables[lang_id];
    if (cache->bytes != NULL) {
        return cache;
    }
    const TSLanguage *lang = pts_language_for_id(lang_id);
    if (lang == NULL) {
        return NULL;
    }
    uint32_t count = ts_language_field_count(lang) + 1u;
    size_t total = 0u;
    for (uint32_t i = 0u; i < count; i++) {
        const char *name = ts_language_field_name_for_id(lang, (TSFieldId)i);
        total += (name != NULL ? strlen(name) : 0u) + 1u;
    }
    if (total == 0u) {
        return NULL;
    }
    uint8_t *buf = (uint8_t *)malloc(total);
    if (buf == NULL) {
        return NULL;
    }
    size_t pos = 0u;
    for (uint32_t i = 0u; i < count; i++) {
        const char *name = ts_language_field_name_for_id(lang, (TSFieldId)i);
        if (name != NULL) {
            size_t len = strlen(name);
            if (len > 0u) {
                memcpy(buf + pos, name, len);
                pos += len;
            }
        }
        buf[pos++] = 0u;
    }
    cache->bytes = buf;
    cache->len = total;
    cache->count = count;
    return cache;
}

uint64_t pts_symbol_names_packed(uint32_t lang_id, uint8_t *dst, size_t dst_len) {
    const PtsPackedNames *tbl = pts_build_packed_symbols(lang_id);
    if (tbl == NULL) {
        return 0u;
    }
    if (dst != NULL && dst_len >= tbl->len) {
        memcpy(dst, tbl->bytes, tbl->len);
    }
    return (uint64_t)tbl->len;
}

uint64_t pts_field_names_packed(uint32_t lang_id, uint8_t *dst, size_t dst_len) {
    const PtsPackedNames *tbl = pts_build_packed_fields(lang_id);
    if (tbl == NULL) {
        return 0u;
    }
    if (dst != NULL && dst_len >= tbl->len) {
        memcpy(dst, tbl->bytes, tbl->len);
    }
    return (uint64_t)tbl->len;
}
