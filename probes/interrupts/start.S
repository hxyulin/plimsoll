.syntax unified
.thumb
.text
.global start
.thumb_func
start:
    bl probe
    bkpt #42
