#!/usr/bin/env python3
"""Turns the published DPDFNet model into the weights file nyxr carries.

Usage: voice_model.py dpdfnet2_48khz_hr.onnx assets/voice.bin
The model comes from https://huggingface.co/Ceva-IP/DPDFNet (Apache-2.0).
Needs the Python packages numpy and onnx. Numbers are written as 16-bit floats
in the order src/denoise.rs reads them.
"""
import sys

import numpy as np
import onnx
from onnx import numpy_helper

model = onnx.load(sys.argv[1])
have = {i.name: numpy_helper.to_array(i) for i in model.graph.initializer}
meta = {p.key: p.value for p in model.metadata_props}
nodes = {n.name.removeprefix("/model/"): n for n in model.graph.node}
out = []


def put(a, *shape):
    assert a.shape == shape, (a.shape, shape)
    out.append(np.asarray(a, np.float32).ravel())


def weights(name):
    return [have[i] for i in nodes[name].input if i in have and have[i].dtype == np.float32]


def swap(a):
    # Gates come as reset, update, new in torch and update, reset, new in ONNX.
    z, r, n = np.split(a, 3)
    return np.concatenate([r, z, n])


def point(name, wide, high):
    w, b = weights(name)
    put(w[:, :, 0, 0].T, wide, high)
    put(b, high)


def depth(name):
    put(weights(name)[0][:, 0, 0, :].T, 3, 64)


def grouped(name, groups, wide, high):
    put(weights(name + "/MatMul")[0], groups, wide, high)
    put(weights(name + "/Add")[0], groups * high)


def cell(name, wide):
    for g in ("Gemm", "Gemm_1"):
        w, b = weights(f"{name}/grucell/{g}")
        put(w.T, wide, 3 * wide)
        put(b, 3 * wide)


def norm(name):
    w, b = weights(name + "/LayerNormalization")
    put(w, 64)
    put(b, 64)


def dual(name):
    for k in range(2):
        b = f"{name}/blocks.{k}"
        w, r, bias, *start = weights(f"{b}/intra_gru/GRU")
        assert not any(s.any() for s in start)
        for d in range(2):  # forwards, then backwards
            put(swap(w[d]).T, 64, 192)
            put(swap(bias[d][:192]), 192)
            put(swap(r[d]).T, 64, 192)
            put(swap(bias[d][192:]), 192)
        put(weights(f"{b}/fc_intra/MatMul")[0], 128, 64)
        put(weights(f"{b}/fc_intra/Add")[0], 64)
        norm(f"{b}/ln_intra")
        cell(f"{b}/inter_gru", 64)
        w, bias = weights(f"{b}/fc_inter/Gemm")
        put(w.T, 64, 64)
        put(bias, 64)
        norm(f"{b}/ln_inter")


w, b = weights("enc/erb_conv0/erb_conv0.1/Conv")
put(w[:, 0].transpose(1, 2, 0), 3, 3, 64)
put(b, 64)
for i in (1, 2, 3):
    depth(f"enc/erb_conv{i}/erb_conv{i}.0/Conv")
    point(f"enc/erb_conv{i}/erb_conv{i}.1/Conv", 64, 64)
dual("enc/dprnn_erb")
for i in (0, 1):
    put(weights(f"enc/df_conv0/df_conv0.1/convs.{i}/Conv")[0][:, 0].transpose(1, 2, 0), 3, 3, 32)
point("enc/df_conv0/df_conv0.2/Conv", 64, 64)
depth("enc/df_conv1/df_conv1.0/Conv")
point("enc/df_conv1/df_conv1.1/Conv", 64, 64)
dual("enc/dprnn_df")
grouped("enc/df_fc_emb/df_fc_emb.0", 32, 96, 16)
grouped("enc/erb_fc_emb/erb_fc_emb.0", 32, 80, 16)
grouped("enc/emb_gru/linear_in/linear_in.0", 16, 64, 16)
cell("enc/emb_gru/gru.0", 256)
grouped("enc/emb_gru/linear_out/linear_out.0", 16, 16, 32)

grouped("erb_dec/emb_gru/linear_in/linear_in.0", 16, 32, 16)
cell("erb_dec/emb_gru/gru.0", 256)
cell("erb_dec/emb_gru/gru.1", 256)
grouped("erb_dec/emb_gru/linear_out/linear_out.0", 16, 16, 32)
grouped("erb_dec/erb_fc_emb/erb_fc_emb.0", 32, 16, 80)
for i, parts in ((3, 2), (2, 2), (1, 3), (0, 0)):
    w, b = weights(f"erb_dec/conv{i}p/conv{i}p.0/Conv")
    put(w[:, 0, 0, 0], 64)
    put(b, 64)
    for k in range(parts):
        depth(f"erb_dec/convt{i}/convt{i}.0/convs.{k}/Conv")
    if parts:
        point(f"erb_dec/convt{i}/convt{i}.1/Conv", 64, 64)
w, b = weights("erb_dec/conv0_out/conv0_out.0/Conv")
put(w[0, :, 0, :].T, 3, 64)
put(b, 1)

grouped("df_dec/df_gru/linear_in/linear_in.0", 8, 64, 32)
cell("df_dec/df_gru/gru.0", 256)
cell("df_dec/df_gru/gru.1", 256)
grouped("df_dec/df_skip", 16, 32, 16)
for i in (0, 1):
    put(weights(f"df_dec/df_convp/df_convp.1/convs.{i}/Conv")[0][..., 0].transpose(2, 1, 0), 5, 32, 5)
point("df_dec/df_convp/df_convp.2/Conv", 10, 10)
grouped("df_dec/df_out/df_out.0", 16, 16, 60)
for key, n, scale in (("erb_norm_init", 481, 1), ("spec_norm_init", 96, 1024)):
    # Small numbers would lose too much as 16-bit floats.
    put(np.array(meta[key].split(","), np.float32) * scale, n)

data = np.concatenate(out)
np.asarray(data, "<f2").tofile(sys.argv[2])
print(f"{len(data)} numbers, largest {np.abs(data).max():.2f}")
