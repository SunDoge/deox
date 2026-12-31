// Linux preview executable. The shared host calls back into the Deox archive.
extern int relay_main(void);
int main(void) { return relay_main(); }
