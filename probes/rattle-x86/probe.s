.text
.global check
check:
    mov rax, rdi
    add rax, rsi
    mov [rdx], rax
    pushfq
    pop rcx
    mov [rdx + 16], rcx
    adc qword ptr [rdx + 8], rdi
    pushfq
    pop rcx
    mov [rdx + 24], rcx
    sbb eax, esi
    pushfq
    pop rcx
    mov [rdx + 32], rcx
    ret
