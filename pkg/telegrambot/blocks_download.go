package telegrambot

import (
	"context"
	"encoding/json"
	"fmt"
	"github.com/georgri/pik_tg_bot/pkg/downloader"
	"github.com/georgri/pik_tg_bot/pkg/util"
	"log"
	"sort"
	"strings"
	"sync"
	"time"
)

const (
	// Use the same backend as pik.ru/search for correct, up-to-date block info.
	BlocksURL = "https://filter.dev-service.tech/api/v1/filter/block?type=1,2&location=2,3&flatLimit=1&blockLimit=2000"

	UpdateBlocksEvery = 1 * time.Hour
)

type BlockSiteData struct {
	Success bool `json:"success"`
	Data    struct {
		Items []struct {
			Id   int64  `json:"id"`
			Name string `json:"name"`
			Path string `json:"path"` // = slug
		} `json:"items"`
	} `json:"data"`
}

func DownloadBlocks() (*BlocksFileData, error) {
	url := BlocksURL
	body, err := downloader.GetUrl(url)
	if err != nil {
		return nil, fmt.Errorf("error while getting url %v: %v", url, err)
	}

	blockSiteData := &BlockSiteData{}
	err = json.Unmarshal(body, blockSiteData)
	if err != nil {
		return nil, err
	}

	blockData := &BlocksFileData{}
	for _, block := range blockSiteData.Data.Items {
		blockData.BlockList = append(blockData.BlockList, BlockInfo{
			ID:   block.Id,
			Name: block.Name,
			Slug: strings.TrimLeft(block.Path, "/"),
		})
	}

	return blockData, nil
}

func UpdateBlocksForever(ctx context.Context, wg *sync.WaitGroup) {
	for {
		select {
		case <-ctx.Done():
			return
		default:
		}

		err := UpdateBlocksOnce(wg)
		if err != nil {
			log.Printf("update blocks failed: %v", err)
		}
		time.Sleep(UpdateBlocksEvery)
	}
}

func UpdateBlocksOnce(wg *sync.WaitGroup) error {
	wg.Add(1)
	defer wg.Done()

	blocks, err := DownloadBlocks()
	if err != nil {
		return fmt.Errorf("unable to download blocks: %v", err)
	}

	newBlocks, err := MergeBlocksWithHardcode(blocks)
	if err != nil {
		return fmt.Errorf("unable to merge downloaded blocks: %v", err)
	}

	err = SyncBlockStorageToFile()
	if err != nil {
		return fmt.Errorf("unable to sync blocks to file: %v", err)
	}

	err = NotifyAboutNewBlocks(newBlocks)
	if err != nil {
		return fmt.Errorf("unable to notify about new blocks: %v", err)
	}

	return nil
}

// NotifyAboutNewBlocks notifies all known chats about the new projects
func NotifyAboutNewBlocks(newBlocks []BlockInfo) error {
	return notifyNewBlocks(newBlocks, "#NewPikProjects")
}

func notifyNewBlocks(newBlocks []BlockInfo, heading string) error {
	if len(newBlocks) == 0 {
		return nil
	}

	sort.Slice(newBlocks, func(i, j int) bool {
		return newBlocks[i].Slug < newBlocks[j].Slug
	})

	var res []string
	res = append(res, heading+"\n")
	for _, block := range newBlocks {
		res = append(res, block.String())
	}
	res = append(res, "\nTo follow new updates, write @pik_checker_bot")
	msg := strings.Join(res, "\n")

	err := SendToAllKnownChats(msg)
	if err != nil {
		return err
	}

	return nil
}

func SendToAllKnownChats(msg string) error {
	chatIDs := GetAllKnownChatIDs()
	for _, chatID := range chatIDs {
		err := SendMessage(chatID, msg)
		if err != nil {
			return err
		}
	}
	return nil
}

func GetAllKnownChatIDs() []int64 {
	var res []int64
	for _, chat := range currentChannels() {
		res = append(res, chat.ChatID)
	}
	res = util.FilterUnique(res, func(i int) int64 {
		return res[i]
	})
	return res
}
