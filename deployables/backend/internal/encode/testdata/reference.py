# /// script
# requires-python = ">=3.11"
# dependencies = ["sentence-transformers==5.*", "torch", "numpy"]
# [[tool.uv.index]]
# url = "https://download.pytorch.org/whl/cpu"
# name = "torch-cpu"
# explicit = true
# [tool.uv.sources]
# torch = { index = "torch-cpu" }
# ///
"""Writes reference.json: what the original python models say, onnx_test.go compares the backend with it.

    uv run reference.py

Run it again after changing the embed model, with repo and commit from ansible/inventory/group_vars/all/main.yml
"""
import json
from pathlib import Path

import torch
from sentence_transformers import CrossEncoder, SentenceTransformer

EMBED = ("hotchpotch/bekko-embedding-v1-a8m", "c721113d59a1d91b447450324f51c4b3332c924a")
# not deployed, but it runs on the backend as models/rerank with its onnx/model_quantized.onnx
RERANK = ("Horizon-Labs/multilingual-reranker-small", "71cee4be46041e0d204350b57189e5903fe735e1")
MAX_TOKENS = 512  # onnxMaxSeq

TEXTS = [
    "Überweisung für Müller: Größe geändert, Straße gesperrt",
    "Your invoice is due on Friday",
    "Rechnung 2217\nDachdeckerei Hollmann\nBitte überweisen Sie 1.340 Euro innerhalb von 14 Tagen.",
    "Party 🎉🎉 am Samstag 👨‍👩‍👧, bring Kuchen mit 🥳",
    "first line\n\n\n\nafter empty lines\r\n\tand a tab   and   spaces ",
    "a <mask> in <b>the</b> text <bos>",
    "日本で一番高い山は？ Привет, как дела?",
    "Der Wasserschaden in der Küche wurde der Versicherung gemeldet, der Gutachter kommt am Montag. " * 60,
    "Hallo Jana,\r\n\r\nder Termin steht:\r\n\tMontag, 9 Uhr\r\n\tRaum 0.17\r\n\r\n> Am 3. Juni schrieb Paul:\r\n>\r\n>   passt dir 9 Uhr?\r\n"
    "\r\n-- \r\nKatrin\r\nTel. +49 123 456789\r\nhttps://example.com/termin?id=42&x=a_b\r\n",
    # without a space
    "Donaudampfschifffahrt" * 100,
    "SGVsbG8gV29ybGQh" * 100,
    "会議は来週の月曜日に変更されました。資料を確認してください。" * 40,
    "请在周五之前支付屋顶维修的发票。" * 60,
]
QUERY = "Wann muss ich die Rechnung für das Dach bezahlen?"
DOCS = [
    TEXTS[2],
    "Invoice for the roof repair\nPlease transfer 1,340 euros within 14 days.",
    "Einladung zum Elternabend\nWir treffen uns am Dienstag um 19 Uhr im Musikraum.",
    "Your flight to Lisbon has changed ✈️",
    TEXTS[7],
]

embed = SentenceTransformer(EMBED[0], revision=EMBED[1], device="cpu", model_kwargs={"dtype": torch.float32})
embed.max_seq_length = MAX_TOKENS
rerank = CrossEncoder(RERANK[0], revision=RERANK[1], device="cpu", max_length=MAX_TOKENS, model_kwargs={"dtype": torch.float32})
vectors = [embed.encode(text, normalize_embeddings=True) for text in TEXTS]
scores = [rerank.predict([(QUERY, doc)], activation_fn=torch.nn.Identity())[0] for doc in DOCS]

reference = {
    "texts": TEXTS,
    "tokens": [embed.tokenizer(text, truncation=True, max_length=MAX_TOKENS)["input_ids"] for text in TEXTS],
    "vectors": [[round(float(x), 5) for x in vector] for vector in vectors],
    "query": QUERY,
    "docs": DOCS,
    "pair_tokens": [
        rerank.tokenizer(QUERY, doc, truncation=True, max_length=MAX_TOKENS)["input_ids"] for doc in DOCS
    ],
    "scores": [round(float(score), 4) for score in scores],
}
lines = ",\n".join(f"{json.dumps(key)}: {json.dumps(value, ensure_ascii=False)}" for key, value in reference.items())
Path(__file__).with_name("reference.json").write_text(f"{{\n{lines}\n}}\n", encoding="utf8", newline="\n")
print(reference["scores"], [len(t) for t in reference["tokens"]], [len(t) for t in reference["pair_tokens"]])
