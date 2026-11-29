/*
 * The registered DMA buffers (bs_record_dma_buffer(), M7), shared by the
 * recorder and the flight recorder. In a file of its own: the linker keeps
 * or drops a file's .backstep as one piece, and the flight recorder does
 * not need the rest of record.c's.
 *
 * SPDX-License-Identifier: MIT
 */
#include "bs_no_fpu.h"
#include "backstep.h"
#include "backstep_mmio.h"

extern struct bs_dma_region bs_dma_table[BS_DMA_REGIONS_MAX];
extern uint32_t bs_dma_table_count;

struct bs_dma_region bs_dma_table[BS_DMA_REGIONS_MAX] BS_STATE;
uint32_t bs_dma_table_count BS_STATE;
