<script setup lang="ts">
import { ref } from 'vue'
import { ArrowRight, History, BookOpen } from 'lucide-vue-next'

const emit = defineEmits<{ create: [name: string]; recover: [] }>()
const name = ref('个人知识库')
</script>

<template>
  <main class="start">
    <form @submit.prevent="name.trim() && emit('create', name.trim())">
      <img class="symbol" src="/icon.png" width="96" height="96" alt="" draggable="false" />
      <h1>欢迎使用栖墨</h1>
      <p>创建第一个知识库，文档和图片保存在这台 Mac 上。</p>
      <label for="book-name">知识库名称</label>
      <div class="field">
        <BookOpen :size="17" />
        <input
          id="book-name"
          v-model="name"
          placeholder="输入知识库名称"
          maxlength="200"
          required
          @focus="($event.target as HTMLInputElement).select()"
        />
      </div>
      <button class="primary" :disabled="!name.trim()">新建知识库<ArrowRight :size="16" /></button>
      <button type="button" class="small-button" @click="emit('recover')">
        <History />从备份恢复
      </button>
    </form>
  </main>
</template>

<style scoped>
.start {
  display: grid;
  place-items: center;
  width: 100%;
  height: 100%;
  background: var(--paper);
}
form {
  width: 346px;
  text-align: center;
  margin-bottom: 4vh;
}
.symbol {
  display: block;
  margin: 0 auto 18px;
}
h1 {
  font-size: 26px;
  font-weight: 650;
  color: var(--ink);
  letter-spacing: -0.4px;
  margin: 0;
}
p {
  color: var(--muted);
  font-size: 13px;
  margin: 8px 0 30px;
}
label {
  display: block;
  text-align: left;
  margin-bottom: 7px;
  font-size: 13px;
  font-weight: 500;
}
.field {
  border-radius: 8px;
  border: 1px solid var(--line);
  color: var(--muted);
  display: flex;
  align-items: center;
  padding: 0 13px;
  gap: 10px;
}
.field:focus-within {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--tint);
}
input {
  flex: 1;
  border: none;
  outline: none;
  background: transparent;
  height: 40px;
  color: var(--ink);
}
.primary {
  width: 100%;
  height: 40px;
  margin: 14px 0;
  border-radius: 8px;
  gap: 9px;
}
.small-button {
  color: var(--muted);
  margin: auto;
  font-size: 13px;
}
</style>
