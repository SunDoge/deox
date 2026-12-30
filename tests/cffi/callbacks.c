#include <stdint.h>
typedef int (*Step)(int16_t,uint8_t);
typedef const int *(*Inspect)(const int *);
struct Table { Step fun; };
int sub(int16_t a,uint8_t b){return a-b;}
Step host(int n){return n?sub:0;}
int dispatch(const struct Table *p,int16_t x){return p->fun?p->fun(x,3):-1;}
int invoke(Step f,int16_t x){return f(x,3);}
Inspect inspect(Inspect f){return f;}
void run(void (*f)(int *),int *x){ f(x); }
