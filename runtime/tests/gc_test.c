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
static const LiteLayout layout = {sizeof(Node), 2, refs, 2, strings};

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
