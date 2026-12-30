; 64-bit storage routines. Buffer layout is shared by Vec and String.
%dx.buffer = type { ptr, i64, i64, i64 }
declare void @llvm.memmove.p0.p0.i64(ptr, ptr, i64, i1 immarg)

define internal ptr @dx.alloc(i64 %limit, i64 %size) {
entry:
  %unlimited = icmp eq i64 %limit, 0
  %fits = icmp ule i64 %size, %limit
  %within = or i1 %unlimited, %fits
  %positive = icmp sge i64 %size, 0
  %allowed = and i1 %positive, %within
  br i1 %allowed, label %allocate, label %fail
allocate:
  %empty = icmp eq i64 %size, 0
  %bytes = select i1 %empty, i64 1, i64 %size
  %p = call ptr @calloc(i64 1, i64 %bytes)
  ret ptr %p
fail:
  ret ptr null
}

; Check count against a byte budget before adding or multiplying. Never
; publish a new pointer/capacity until realloc has succeeded.
define internal i1 @dx.reserve(ptr %v, i64 %extra, i64 %stride) {
entry:
  %lp = getelementptr %dx.buffer, ptr %v, i32 0, i32 1
  %cp = getelementptr %dx.buffer, ptr %v, i32 0, i32 2
  %ap = getelementptr %dx.buffer, ptr %v, i32 0, i32 3
  %len = load i64, ptr %lp
  %cap = load i64, ptr %cp
  %avail = sub i64 %cap, %len
  %enough = icmp ule i64 %extra, %avail
  br i1 %enough, label %ok, label %check
check:
  %limit = load i64, ptr %ap
  %zero = icmp eq i64 %limit, 0
  %large = icmp slt i64 %limit, 0
  %clamp = or i1 %zero, %large
  %bytes = select i1 %clamp, i64 9223372036854775807, i64 %limit
  %max = udiv i64 %bytes, %stride
  %room = sub i64 %max, %len
  %fits = icmp ule i64 %extra, %room
  br i1 %fits, label %grow, label %fail
grow:
  %need = add i64 %extra, %len
  %double = shl i64 %cap, 1
  %bigger = icmp ugt i64 %double, %need
  %preferred = select i1 %bigger, i64 %double, i64 %need
  %over = icmp ugt i64 %preferred, %max
  %newcap = select i1 %over, i64 %max, i64 %preferred
  %size = mul i64 %newcap, %stride
  %old = load ptr, ptr %v
  %new = call ptr @realloc(ptr %old, i64 %size)
  %null = icmp eq ptr %new, null
  br i1 %null, label %fail, label %publish
publish:
  store ptr %new, ptr %v
  store i64 %newcap, ptr %cp
  br label %ok
ok:
  ret i1 true
fail:
  ret i1 false
}

; Reject overlong encodings, surrogates, incomplete sequences and > U+10FFFF.
define internal i1 @dx.utf8(ptr %data, i64 %len) {
entry:
  br label %loop
loop:
  %i = phi i64 [0, %entry], [%next, %advance]
  %left = phi i8 [0, %entry], [%remain, %advance]
  %lo = phi i8 [128, %entry], [%low, %advance]
  %hi = phi i8 [191, %entry], [%high, %advance]
  %start = icmp eq i8 %left, 0
  %done = icmp eq i64 %i, %len
  br i1 %done, label %end, label %read
read:
  %p = getelementptr i8, ptr %data, i64 %i
  %b = load i8, ptr %p
  br i1 %start, label %lead, label %cont
cont:
  %ge = icmp uge i8 %b, %lo
  %le = icmp ule i8 %b, %hi
  %valid = and i1 %ge, %le
  %dec = sub i8 %left, 1
  br i1 %valid, label %advance, label %reject
lead:
  %ascii = icmp ult i8 %b, 128
  %offset = sub i8 %b, 194
  %multibyte = icmp ule i8 %offset, 50
  %legal = or i1 %ascii, %multibyte
  %three = icmp uge i8 %b, 224
  %four = icmp uge i8 %b, 240
  %a = select i1 %three, i8 2, i8 1
  %n = select i1 %four, i8 3, i8 %a
  %count = select i1 %ascii, i8 0, i8 %n
  %e0 = icmp eq i8 %b, 224
  %ed = icmp eq i8 %b, 237
  %f0 = icmp eq i8 %b, 240
  %f4 = icmp eq i8 %b, 244
  %l = select i1 %e0, i8 160, i8 128
  %h = select i1 %ed, i8 159, i8 191
  %min = select i1 %f0, i8 144, i8 %l
  %max = select i1 %f4, i8 143, i8 %h
  br i1 %legal, label %advance, label %reject
advance:
  %remain = phi i8 [%dec, %cont], [%count, %lead]
  %low = phi i8 [128, %cont], [%min, %lead]
  %high = phi i8 [191, %cont], [%max, %lead]
  %next = add i64 %i, 1
  br label %loop
end:
  ret i1 %start
reject:
  ret i1 false
}

define internal i1 @dx.append(ptr %v, ptr %src, i64 %n) {
entry:
  %valid = call i1 @dx.utf8(ptr %src, i64 %n)
  br i1 %valid, label %prepare, label %fail
prepare:
  %appended = call i1 @dx.extend(ptr %v, ptr %src, i64 %n, i64 1)
  ret i1 %appended
fail:
  ret i1 false
}

; Append a slice of Copy elements, possibly a view into this very buffer.
; Keep its *byte* offset across realloc. dx.reserve bounds both products.
define internal i1 @dx.extend(ptr %v, ptr %src, i64 %n, i64 %size) {
entry:
  %lp = getelementptr %dx.buffer, ptr %v, i32 0, i32 1
  %len = load i64, ptr %lp
  %used = mul i64 %len, %size
  %old = load ptr, ptr %v
  %base = ptrtoint ptr %old to i64
  %from = ptrtoint ptr %src to i64
  %offset = sub i64 %from, %base
  %alias = icmp ult i64 %offset, %used
  %zero = icmp eq i64 %size, 0
  %stride = select i1 %zero, i64 1, i64 %size
  %ok = call i1 @dx.reserve(ptr %v, i64 %n, i64 %stride)
  br i1 %ok, label %copy, label %fail
copy:
  %data = load ptr, ptr %v
  %rebased = getelementptr i8, ptr %data, i64 %offset
  %input = select i1 %alias, ptr %rebased, ptr %src
  %out = getelementptr i8, ptr %data, i64 %used
  %bytes = mul i64 %n, %size
  call void @llvm.memmove.p0.p0.i64(ptr %out, ptr %input, i64 %bytes, i1 false)
  %end = add i64 %len, %n
  store i64 %end, ptr %lp
  ret i1 true
fail:
  ret i1 false
}
