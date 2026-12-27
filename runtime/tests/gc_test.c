#include "../lite.h"

#include <assert.h>
#include <stddef.h>

typedef struct {
    int id;
    LiteString *name;
} Value;

typedef struct Node {
    uintptr_t untraced;
    struct Node *left;
    Value value;
    struct Node *right;
    LiteString *label;
} Node;

static const uint64_t refs[] = {offsetof(Node, left), offsetof(Node, right)};
static const uint64_t strings[] = {offsetof(Node, value.name), offsetof(Node, label)};
static const LiteLayout layout = {sizeof(Node), 2, refs, 2, strings, NULL};

typedef struct {
    LiteString *fixed;
    int32_t tag;
    union { LiteString *text; uint64_t number; } payload;
} Tagged;

static int finalized;

static void finalize(void *object) {
    Tagged *v = object;
    ++finalized;
    if (v->tag == 1) lite_release(v->payload.text);
}

static void tagged_fields(void) {
    static const uint64_t fixed[] = {offsetof(Tagged, fixed)};
    static const LiteLayout tagged = {sizeof(Tagged), 0, NULL, 1, fixed, finalize};
    LiteString *s = lite_int(7);
    LiteRoot root;
    void *slot = lite_gc_alloc(&tagged);
    lite_gc_push(&root, &slot);
    Tagged *v = slot;
    v->fixed = s;
    lite_retain(s);
    v->tag = 1;
    v->payload.text = s;
    lite_retain(s);
    lite_gc_collect();
    assert(!finalized && s->rc == 3);
    lite_release(v->payload.text);
    v->tag = 0;
    v->payload.number = UINT64_MAX;
    lite_gc_pop(&root);
    lite_gc_collect();
    assert(finalized == 1 && s->rc == 1);

    v = lite_gc_alloc(&tagged);
    v->tag = 1;
    v->fixed = v->payload.text = s;
    lite_retain(s);
    lite_retain(s);
    lite_gc_collect();
    lite_gc_collect();
    assert(finalized == 2 && s->rc == 1 && !lite_gc_live());
    lite_release(s);
}

static void cycle(void) {
    LiteRoot root, inner;
    void *head = NULL;
    lite_gc_push(&root, &head);
    Node *a = head = lite_gc_alloc(&layout);
    assert(!a->left && !a->right && !a->value.name && !a->label);
    a->value.id = 42;
    Node *b = lite_gc_alloc(&layout);
    a->right = b;
    b->left = a;
    b->right = b;
    LiteString *name = lite_int(42);
    a->value.name = name;
    lite_retain(name);
    b->label = name;
    lite_retain(name);

    void *temp = lite_gc_alloc(&layout);
    lite_gc_push(&inner, &temp);
    ((Node *)temp)->label = name;
    lite_retain(name);
    a->untraced = (uintptr_t)temp;
    lite_gc_collect();
    assert(lite_gc_live() == 3 && name->rc == 4);
    lite_gc_pop(&inner);
#ifdef LITE_TEST
    lite_gc_probe();
#else
    lite_gc_collect();
#endif
    assert(lite_gc_live() == 2 && name->rc == 3);
    assert(head == a && a->right == b && b->left == a && a->value.id == 42);
    head = NULL;
    lite_gc_collect();
    assert(!lite_gc_live() && name->rc == 1);
    lite_gc_pop(&root);
    lite_release(name);
}

static void automatic_collection(void) {
#ifdef LITE_TEST
    lite_gc_alloc(&layout);
    lite_gc_alloc(&layout);
    assert(lite_gc_live() == 1);
#else
    for (int i = 0; i < 10000; ++i) lite_gc_alloc(&layout);
    assert(lite_gc_live() < 10000);
    LiteRoot root;
    void *head = NULL;
    lite_gc_push(&root, &head);
    for (int i = 0; i < 100000; ++i) {
        Node *node = lite_gc_alloc(&layout);
        node->value.id = i;
        node->left = head;
        head = node;
    }
    lite_gc_collect();
    assert(lite_gc_live() == 100000);
    Node *node = head;
    for (int i = 99999; i >= 0; --i) {
        assert(node && node->value.id == i);
        node = node->left;
    }
    assert(!node);
    lite_gc_pop(&root);
#endif
}

int main(void) {
    cycle();
    tagged_fields();
    automatic_collection();
#ifdef LITE_TEST
    lite_gc_probe();
    lite_report();
#else
    lite_gc_collect();
#endif
    assert(!lite_gc_live());
    return 0;
}
